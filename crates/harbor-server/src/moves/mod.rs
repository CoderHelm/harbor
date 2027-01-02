//! A club's move from another system: where it stands, what is next, and the way back.

pub mod after;
pub mod again;
pub mod balances;
pub mod choose;
pub mod classes;
pub mod connections;
pub mod demo;
pub mod feeds;
pub mod handback;
pub mod joins;
pub mod look;
pub mod owner;
pub mod payers;
pub mod proof;
pub mod shares;
pub mod sheet;
pub mod steps;
pub mod turn;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::moving::{self, ASKS, CANNOT_MOVE, Planned, Size};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::db::{fixed, lock_key, one_moment, today};
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::zip_up;

#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct MoveRow {
    pub id: Uuid,
    pub name: String,
    pub club_id: Option<Uuid>,
    /// The short name of the current system, as in its imports.
    pub source: Option<String>,
    pub size: String,
    pub switch_on: NaiveDate,
    pub billing_day: i32,
    pub lead: String,
    /// `preparing`, `switched`, `closed` or `dropped`.
    pub state: String,
    pub frozen_at: Option<DateTime<Utc>>,
    pub last_import_id: Option<Uuid>,
    pub sample: i32,
    pub switched_at: Option<DateTime<Utc>>,
    pub keep_files: bool,
    pub closed_at: Option<DateTime<Utc>>,
    pub version: i32,
}

pub(crate) const MOVE: &str = "SELECT id, name, club_id, source, size, switch_on, billing_day, lead, state, frozen_at, last_import_id, sample, switched_at, keep_files, closed_at, version FROM platform.move";

/// A move the caller may work on. It brings what every club shares, such as people and plans, so the permission has
/// to be there for all of them.
pub(crate) async fn one(db: &mut PgConnection, caller: &Caller, permission: &str, id: Uuid) -> Result<MoveRow> {
    caller.need(permission)?;
    let found: Option<MoveRow> = sqlx::query_as(fixed(format!("{MOVE} WHERE id = $1"))).bind(id).fetch_optional(db).await?;
    found.ok_or_else(|| Error::not_found("move"))
}

/// A move whose own club is enough, for what concerns nobody else. Whoever has these permissions at other clubs only is told
/// that there is no such move.
pub(crate) async fn one_there(db: &mut PgConnection, caller: &Caller, permissions: &[&str], id: Uuid) -> Result<MoveRow> {
    permissions.iter().try_for_each(|p| caller.need_any(&[p]))?;
    let found: Option<MoveRow> = sqlx::query_as(fixed(format!("{MOVE} WHERE id = $1"))).bind(id).fetch_optional(db).await?;
    let about = found.ok_or_else(|| Error::not_found("move"))?;
    match about.club_id {
        Some(club) => permissions.iter().try_for_each(|p| caller.need_of(p, club, "move"))?,
        None => permissions.iter().try_for_each(|p| caller.need(p))?,
    }
    Ok(about)
}

/// The same as `one`, held until the end of the change.
pub(crate) async fn hold(db: &mut PgConnection, caller: &Caller, permission: &str, id: Uuid) -> Result<MoveRow> {
    caller.need(permission)?;
    sqlx::query("SELECT 1 FROM platform.move WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *db).await?;
    one(db, caller, permission, id).await
}

impl MoveRow {
    pub fn club(&self) -> Result<Uuid> {
        self.club_id.ok_or_else(|| Error::conflict("Nothing of this club is in Harbor yet. Load its files first."))
    }
    pub fn source(&self) -> Result<&str> {
        self.source.as_deref().ok_or_else(|| Error::conflict("Say first which system this club comes from."))
    }
    pub fn preparing(&self) -> Result<()> {
        match self.state.as_str() {
            "preparing" => Ok(()),
            "switched" => Err(Error::conflict("This club has switched. Go back first to change this.")),
            _ => Err(Error::conflict("This move is over.")),
        }
    }
}

/// Loads and turns never overlap: a load takes this together with other loads, a turn takes it alone.
pub(crate) async fn alone(db: &mut PgConnection, with_loads: bool) -> Result<()> {
    let sql = if with_loads { "SELECT pg_advisory_xact_lock_shared($1)" } else { "SELECT pg_advisory_xact_lock($1)" };
    sqlx::query(sql).bind(lock_key("moves")).execute(db).await?;
    Ok(())
}

/// Waits for every write under way before Harbor or the current system takes over. Take it after `alone` and the schedule's lock.
pub(crate) async fn changing_hands(db: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT platform.changing_hands()").execute(db).await?;
    Ok(())
}

/// A moment for a sentence, by the clock of the club.
pub(crate) async fn clock(db: &mut PgConnection, club: Option<Uuid>, at: DateTime<Utc>) -> Result<String> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce((SELECT to_char(platform.local($2, zone_moments, zone_offsets), 'YYYY-MM-DD HH24:MI') FROM platform.club WHERE id = $1), to_char($2 AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI \"UTC\"'))",
    )
    .bind(club)
    .bind(at)
    .fetch_one(db)
    .await?)
}

pub(crate) async fn no_load(db: &mut PgConnection, source: &str) -> Result<()> {
    let busy: Option<String> =
        sqlx::query_scalar("SELECT name FROM platform.import_batch WHERE source = $1 AND state = 'loading' LIMIT 1").bind(source).fetch_optional(db).await?;
    busy.map_or(Ok(()), |name| Err(Error::conflict(format!("An import is loading now: {name}. Wait until it is done."))))
}

/// Whether a load may begin, as far as moves are concerned.
pub async fn before_load(db: &mut PgConnection, batch: Uuid, source: &str, last_for: Option<Uuid>) -> Result<()> {
    alone(db, true).await?;
    let returning: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform.move_turn t JOIN platform.move m ON m.id = t.move_id WHERE m.source = $1 AND t.state IN ('switching', 'returning'))",
    )
    .bind(source)
    .fetch_one(&mut *db)
    .await?;
    if returning {
        return Err(Error::conflict("A club from this system is switching right now. Load this when it is done."));
    }
    // A load that carries on is the last import it was before.
    let last_for = match last_for {
        Some(id) => Some(id),
        None => sqlx::query_scalar::<_, Option<Uuid>>("SELECT last_for FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&mut *db).await?,
    };
    let Some(id) = last_for else { return Ok(()) };
    let fits: Option<(bool, bool)> = sqlx::query_as("SELECT source = $2 AND state = 'preparing', frozen_at IS NOT NULL FROM platform.move WHERE id = $1")
        .bind(id)
        .bind(source)
        .fetch_optional(&mut *db)
        .await?;
    match fits {
        Some((true, true)) => {}
        Some((true, false)) => return Err(Error::conflict("Stop the regular imports for this club first. Then this can be its last one.")),
        _ => return Err(Error::invalid("last_for", "This move is not from this system, or it is not being prepared.")),
    }
    let (whole, chosen, club): (bool, Option<sqlx::types::Json<choose::Chosen>>, Option<String>) = sqlx::query_as(
        "SELECT b.whole, b.chosen, (SELECT r.source_key FROM platform.import_record r JOIN platform.move m ON m.club_id = r.target_id WHERE m.id = $2 AND r.source = $3 AND r.file = 'clubs' LIMIT 1)
         FROM platform.import_batch b WHERE b.id = $1",
    )
    .bind(batch)
    .bind(id)
    .bind(source)
    .fetch_one(db)
    .await?;
    // Clubs that are left out are not in the way of one that comes.
    let holds = chosen.is_none_or(|c| c.is_by_club() && club.is_some_and(|key| c.clubs.contains(&key)));
    if whole && holds { Ok(()) } else { Err(Error::conflict("The last import has to hold everything. This one holds only a part.")) }
}

/// Ties clubs that just arrived to their moves, and remembers a last import.
pub async fn loaded(db: &mut PgConnection, batch: Uuid, source: &str) -> Result<()> {
    // Where somebody said which club is which, that counts and not the name.
    let mut new: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE platform.move m SET club_id = r.target_id, updated_at = now(), version = m.version + 1
         FROM platform.connected_match x JOIN platform.app_connection a ON a.id = x.connection_id JOIN platform.feed f ON f.id = a.feed_id
         JOIN platform.import_record r ON r.source = f.source AND r.file = 'clubs' AND r.source_key = x.key
         WHERE x.move_id = m.id AND f.source = $1 AND m.club_id IS NULL AND m.state = 'preparing'
           AND NOT EXISTS (SELECT 1 FROM platform.move o WHERE o.club_id = r.target_id AND o.state IN ('preparing', 'switched'))
         RETURNING m.id, r.target_id",
    )
    .bind(source)
    .fetch_all(&mut *db)
    .await?;
    let named: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE platform.move m SET club_id = c.id, updated_at = now(), version = m.version + 1
         FROM platform.club c JOIN platform.import_record r ON r.file = 'clubs' AND r.target_id = c.id
         WHERE m.club_id IS NULL AND m.state = 'preparing' AND m.source = $1 AND r.source = $1 AND lower(c.name) = lower(m.name)
           AND NOT EXISTS (SELECT 1 FROM platform.connected_match x WHERE x.move_id = m.id)
           -- a club that Harbor charges is given back by a person, never by a load
           AND NOT billing.charged_here(c.id, $2)
           AND NOT EXISTS (SELECT 1 FROM platform.move o WHERE o.club_id = c.id AND o.state IN ('preparing', 'switched'))
         RETURNING m.id, c.id",
    )
    .bind(source)
    .bind(batch)
    .fetch_all(&mut *db)
    .await?;
    new.extend(named);
    for (_, club) in new {
        follow_club(db, club).await?;
    }
    sqlx::query("UPDATE platform.move m SET last_import_id = b.id, updated_at = now() FROM platform.import_batch b WHERE b.id = $1 AND m.id = b.last_for AND m.state = 'preparing'")
        .bind(batch)
        .execute(db)
        .await?;
    Ok(())
}

/// From here on the current system runs everything of this club, and Harbor follows.
async fn follow_club(db: &mut PgConnection, club: Uuid) -> Result<()> {
    sqlx::query(
        "INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), $1, a, 'there' FROM unnest($2::text[]) a
         ON CONFLICT (club_id, area, activity_id) DO NOTHING",
    )
    .bind(club)
    .bind(owner::AREAS.iter().map(|a| a.0).collect::<Vec<_>>())
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE platform.club SET state = 'planned' WHERE id = $1 AND state <> 'planned'").bind(club).execute(db).await?;
    Ok(())
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct MoveChoice {
    /// What the club is called. A club that arrives in an import under this name is tied to it.
    pub name: String,
    pub club_id: Option<Uuid>,
    pub source: Option<String>,
    pub size: Size,
    pub switch_on: NaiveDate,
    /// The day of the month on which this club bills.
    pub billing_day: i32,
    #[serde(default)]
    pub lead: String,
    /// How many members staff compare by eye.
    pub sample: Option<i32>,
    /// Keep the files of the last import after the move.
    #[serde(default)]
    pub keep_files: bool,
}

#[derive(Serialize, ToSchema)]
pub struct Move {
    #[serde(flatten)]
    pub about: MoveRow,
    pub steps: Vec<steps::StepNow>,
    /// The first step with a fault in it, else the first that is not done.
    pub next: Option<String>,
    pub gates: Vec<steps::Gate>,
    pub dates: Vec<Planned>,
    pub notes: Vec<String>,
    /// Every time Harbor took over something of this club, newest first.
    pub turns: Vec<turn::Turn>,
}

fn size(text: &str) -> Size {
    if text == "large" { Size::Large } else { Size::Small }
}

pub(crate) async fn whole(db: &mut PgConnection, about: MoveRow) -> Result<Move> {
    let (steps, gates) = steps::now(db, &about).await?;
    let day = today(db, about.club_id).await?;
    let (dates, notes) = moving::plan(size(&about.size), about.switch_on, about.billing_day.unsigned_abs(), day);
    let next = steps.iter().find(|s| s.state == "wrong").or_else(|| steps.iter().find(|s| s.state != "done")).map(|s| s.key.clone());
    let turns = turn::of(db, about.id).await?;
    Ok(Move { steps, next, gates, dates, notes, turns, about })
}

/// Every club's move and where it stands. Clubs move on their own dates.
#[utoipa::path(get, path = "/v1/moves", operation_id = "listMoves", tag = "Moving data", responses((status = 200, body = [Move])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Move>>> {
    caller.need("imports.run")?;
    let mut db = one_moment(&app.pool).await?;
    let rows: Vec<MoveRow> =
        sqlx::query_as(fixed(format!("{MOVE} WHERE state <> 'dropped' ORDER BY state = 'closed', switch_on, name"))).fetch_all(&mut *db).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(whole(&mut db, row).await?);
    }
    Ok(Json(out))
}

#[utoipa::path(get, path = "/v1/moves/{id}", operation_id = "readMove", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = Move), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Move>> {
    // A switch that is done in the middle of this would show its turn as switched and the club as not.
    let mut db = one_moment(&app.pool).await?;
    let about = one(&mut db, &caller, "imports.run", id).await?;
    Ok(Json(whole(&mut db, about).await?))
}

fn sound(body: &MoveChoice) -> Result<()> {
    if body.name.trim().is_empty() {
        return Err(Error::invalid("name", "Say which club this is."));
    }
    if !(1..=31).contains(&body.billing_day) {
        return Err(Error::invalid("billing_day", "Choose a day from 1 to 31."));
    }
    if body.sample.is_some_and(|s| !(5..=200).contains(&s)) {
        return Err(Error::invalid("sample", "Choose between 5 and 200 members."));
    }
    let plain = |s: &str| !s.is_empty() && s.len() <= 60 && s != "harbor" && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if body.source.as_deref().is_some_and(|s| !plain(s)) {
        return Err(Error::invalid("source", "Use the short name of the system, as in its imports: small letters, digits and hyphens."));
    }
    Ok(())
}

/// Writes the choices of a move. The club is followed from the moment it is known.
async fn write(db: &mut PgConnection, id: Uuid, body: &MoveChoice) -> Result<()> {
    if let Some(club) = body.club_id {
        let taken: Option<String> = sqlx::query_scalar("SELECT name FROM platform.move WHERE club_id = $1 AND id <> $2 AND state IN ('preparing', 'switched')")
            .bind(club)
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
        if let Some(name) = taken {
            return Err(Error::conflict(format!("This club already has a move: {name}.")));
        }
        let known: Option<i32> = sqlx::query_scalar("SELECT 1 FROM platform.club WHERE id = $1").bind(club).fetch_optional(&mut *db).await?;
        known.ok_or_else(|| Error::invalid("club_id", "There is no such club."))?;
    }
    sqlx::query(
        "INSERT INTO platform.move AS m (id, name, club_id, source, size, switch_on, billing_day, lead, sample, keep_files) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, club_id = coalesce(excluded.club_id, m.club_id), source = excluded.source, size = excluded.size, switch_on = excluded.switch_on,
           billing_day = excluded.billing_day, lead = excluded.lead, sample = excluded.sample, keep_files = excluded.keep_files, version = m.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(body.name.trim())
    .bind(body.club_id)
    .bind(&body.source)
    .bind(if body.size == Size::Large { "large" } else { "small" })
    .bind(body.switch_on)
    .bind(body.billing_day)
    .bind(body.lead.trim())
    .bind(body.sample.unwrap_or(20))
    .bind(body.keep_files)
    .execute(&mut *db)
    .await?;
    if let Some(club) = body.club_id {
        follow_club(db, club).await?;
    }
    Ok(())
}

pub(crate) async fn begin_move(db: &mut PgConnection, actor: &Value, id: Uuid, body: &MoveChoice) -> Result<()> {
    write(db, id, body).await?;
    sheet::seed(db, id, body.switch_on).await?;
    noted(db, actor, "move.started", id, None, None, Some(json!(body))).await?;
    event(db, actor, "move.started", ("move", id), 1, json!({ "club_id": body.club_id })).await
}

/// Start a club's move.
#[utoipa::path(post, path = "/v1/moves", operation_id = "startMove", tag = "Moving data", request_body = MoveChoice, responses((status = 201, body = Move), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<MoveChoice>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    sound(&body)?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/moves");
    let tx = &mut change.tx;
    alone(tx, false).await?;
    let id = Uuid::now_v7();
    begin_move(tx, &caller.actor(), id, &body).await?;
    let about = one(tx, &caller, "imports.run", id).await?;
    let answer = Answer::new(StatusCode::CREATED, about.version, &whole(tx, about).await?)?;
    change.finish(&app, answer).await
}

/// Change the dates or who leads. Lines of the run sheet move with the day of the switch.
#[utoipa::path(put, path = "/v1/moves/{id}", operation_id = "changeMove", tag = "Moving data", params(("id" = Uuid, Path)), request_body = MoveChoice,
    responses((status = 200, body = Move), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<MoveChoice>) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    sound(&body)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}"));
    let tx = &mut change.tx;
    let before = hold(tx, &caller, "imports.run", id).await?;
    if expected_version(&headers)? != before.version {
        return Err(Error::stale());
    }
    before.preparing()?;
    if before.club_id.is_some() && body.club_id.is_some_and(|c| Some(c) != before.club_id) {
        return Err(Error::invalid("club_id", "This move belongs to another club. Drop it and start one for this club."));
    }
    write(tx, id, &body).await?;
    sqlx::query("UPDATE platform.move_line SET day = day + ($2::date - $3::date), version = version + 1 WHERE move_id = $1 AND NOT rehearsal AND $2 <> $3")
        .bind(id)
        .bind(body.switch_on)
        .bind(before.switch_on)
        .execute(&mut **tx)
        .await?;
    noted(tx, &caller.actor(), "move.changed", id, None, Some(json!(before)), Some(json!(body))).await?;
    let about = one(tx, &caller, "imports.run", id).await?;
    let answer = Answer::new(StatusCode::OK, about.version, &whole(tx, about).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Why {
    pub reason: String,
}

impl Why {
    pub fn text(&self) -> Result<&str> {
        let text = self.reason.trim();
        if text.len() < 3 { Err(Error::invalid("reason", "Say why, in a few words.")) } else { Ok(text) }
    }
}

/// Give up a move that has not switched. What was loaded stays as it is, and the current system goes on running the club.
#[utoipa::path(post, path = "/v1/moves/{id}/drop", operation_id = "dropMove", tag = "Moving data", params(("id" = Uuid, Path)), request_body = Why, responses((status = 200, body = Move), (status = 409, body = Problem)))]
pub async fn drop_move(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Why>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let Json(body) = body?;
    let why = body.text()?.to_string();
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/drop"));
    let tx = &mut change.tx;
    alone(tx, false).await?;
    let about = hold(tx, &caller, "settings.manage", id).await?;
    about.preparing()?;
    if sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.move_turn WHERE move_id = $1 AND state IN ('switching', 'switched', 'returning'))")
        .bind(id)
        .fetch_one(&mut **tx)
        .await?
    {
        return Err(Error::conflict("Harbor runs some of this club already. Go back with that first."));
    }
    sqlx::query("UPDATE platform.move SET state = 'dropped', closed_at = now(), version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    noted(tx, &caller.actor(), "move.dropped", id, None, None, Some(json!({ "reason": why }))).await?;
    let about = one(tx, &caller, "settings.manage", id).await?;
    let answer = Answer::new(StatusCode::OK, about.version, &whole(tx, about).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, ToSchema)]
pub struct AskNow {
    pub key: String,
    pub label: String,
    pub holds: String,
    pub why: String,
    /// What the report is usually called.
    pub called: String,
    pub needed: bool,
    /// Harbor cannot load this yet. Ask for it while you can, and keep the file.
    pub later: bool,
    /// Comes from the payment provider, not from the club system.
    pub from_payments: bool,
    /// `wanted`, `asked`, `here` or `none`.
    pub state: String,
    /// Harbor saw it in an import.
    pub measured: bool,
    pub note: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Asks {
    pub asks: Vec<AskNow>,
    /// A letter to the current provider with what is still wanted.
    pub letter: String,
    /// What no provider can hand over, and why.
    pub cannot_move: Vec<(String, String)>,
}

pub(crate) async fn asks_now(db: &mut PgConnection, about: &MoveRow) -> Result<Vec<AskNow>> {
    let said: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT kind, state, note FROM platform.move_ask WHERE move_id = $1").bind(about.id).fetch_all(&mut *db).await?;
    let came: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT c ->> 'file' FROM platform.import_batch b, jsonb_array_elements(b.preview) c WHERE b.source = $1 AND (c ->> 'rows')::bigint > 0",
    )
    .bind(&about.source)
    .fetch_all(db)
    .await?;
    let now = |a: &moving::Ask| {
        let said = said.iter().find(|s| s.0 == a.key);
        let measured = !a.files.is_empty() && a.files.iter().any(|f| came.iter().any(|c| c == f));
        AskNow {
            key: a.key.into(),
            label: a.label.into(),
            holds: a.holds.into(),
            why: a.why.into(),
            called: a.called.into(),
            needed: a.needed,
            later: a.later,
            from_payments: a.from_payments,
            state: if measured { "here".into() } else { said.map_or("wanted".into(), |s| s.1.clone()) },
            measured,
            note: said.and_then(|s| s.2.clone()),
        }
    };
    Ok(ASKS.iter().map(now).collect())
}

/// What to ask the current provider for, what came, and a letter that asks for the rest.
#[utoipa::path(get, path = "/v1/moves/{id}/asks", operation_id = "readAsks", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = Asks), (status = 404, body = Problem)))]
pub async fn asks(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Asks>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "imports.run", id).await?;
    let asks = asks_now(&mut db, &about).await?;
    let open: Vec<&str> = asks.iter().filter(|a| !matches!(a.state.as_str(), "here" | "none")).map(|a| a.key.as_str()).collect();
    let actor = caller.actor();
    let from = if about.lead.is_empty() { actor["name"].as_str().unwrap_or_default() } else { &about.lead };
    let letter = moving::letter(&about.name, from, &open);
    Ok(Json(Asks { asks, letter, cannot_move: CANNOT_MOVE.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect() }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AskChoice {
    /// `asked`, `here`, or `none` with a note that says why you do without.
    pub state: String,
    pub note: Option<String>,
}

#[utoipa::path(put, path = "/v1/moves/{id}/asks/{kind}", operation_id = "saveAsk", tag = "Moving data", params(("id" = Uuid, Path), ("kind" = String, Path)), request_body = AskChoice, responses((status = 200, body = AskChoice), (status = 422, body = Problem)))]
pub async fn save_ask(
    State(app): State<App>,
    caller: Caller,
    Path((id, kind)): Path<(Uuid, String)>,
    headers: HeaderMap,
    body: Sent<AskChoice>,
) -> Result<Answer> {
    caller.need("imports.run")?;
    let Json(body) = body?;
    if moving::ask(&kind).is_none() {
        return Err(Error::not_found("kind of data"));
    }
    if !matches!(body.state.as_str(), "asked" | "here" | "none") {
        return Err(Error::invalid("state", "Say asked, here or none."));
    }
    if body.state == "none" && body.note.as_deref().is_none_or(|n| n.trim().is_empty()) {
        return Err(Error::invalid("note", "Say why you do without it."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/moves/{id}/asks/{kind}"));
    let tx = &mut change.tx;
    one(tx, &caller, "imports.run", id).await?;
    sqlx::query(
        "INSERT INTO platform.move_ask (move_id, kind, state, note, actor) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (move_id, kind) DO UPDATE SET state = excluded.state, note = excluded.note, actor = excluded.actor, at = now()",
    )
    .bind(id)
    .bind(&kind)
    .bind(&body.state)
    .bind(&body.note)
    .bind(caller.actor())
    .execute(&mut **tx)
    .await?;
    noted(tx, &caller.actor(), "move.asked", id, None, None, Some(json!({ "kind": kind, "state": body.state }))).await?;
    let answer = Answer::new(StatusCode::OK, 1, &body)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewReason {
    /// `refused` for rows that stay refused, `billing` for a cause of differences, `payer` for someone who
    /// needs no payment method, `gone` for a record that is missing from a complete export.
    pub about: String,
    pub key: String,
    pub reason: String,
    /// For `refused`, how many rows were shown. The reason is not taken when there are more or fewer by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<i64>,
}

/// Say why something may stay as it is. It counts from then on, with your name under it.
#[utoipa::path(post, path = "/v1/moves/{id}/reasons", operation_id = "addMoveReason", tag = "Moving data", params(("id" = Uuid, Path)), request_body = NewReason, responses((status = 201, body = NewReason), (status = 422, body = Problem)))]
pub async fn add_reason(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewReason>) -> Result<Answer> {
    caller.need_any(&["imports.run", "billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let permission = match body.about.as_str() {
        "refused" | "gone" => "imports.run",
        "billing" | "payer" => "billing.write",
        _ => return Err(Error::invalid("about", "Say refused, billing, payer or gone.")),
    };
    caller.need(permission)?;
    if permission == "billing.write" {
        caller.bills_a_club().iter().try_for_each(|p| caller.need(p))?;
    }
    if body.reason.trim().len() < 3 {
        return Err(Error::invalid("reason", "Say why, in a few words."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/reasons"));
    let tx = &mut change.tx;
    let about = hold(tx, &caller, permission, id).await?;
    let shown = if body.about == "refused" { shown(tx, &about, &body).await? } else { None };
    let new = explain(tx, id, (&body.about, &body.key, body.reason.trim()), None, &caller.actor(), json!(body)).await?;
    if let Some((own, everywhere)) = shown {
        sqlx::query("UPDATE platform.move_reason SET key = id::text, seen = $2, seen_everywhere = $3 WHERE id = $1")
            .bind(new)
            .bind(own)
            .bind(everywhere)
            .execute(&mut **tx)
            .await?;
    }
    let answer = Answer::new(StatusCode::CREATED, 1, &body)?;
    change.finish(&app, answer).await
}

/// The sentences a reason for refused rows is given for. It counts for what this club was shown, and another club has to
/// look at its own rows. Nothing when an older reason stands there, which counts for its sentence everywhere.
async fn shown(db: &mut PgConnection, about: &MoveRow, body: &NewReason) -> Result<Option<(Vec<String>, Vec<String>)>> {
    let apart = payers::all(db, about, None).await?;
    let of: Vec<_> = steps::refused_groups(db, about, &apart).await?.into_iter().filter(|g| g.key == body.key).collect();
    if of.is_empty() || body.rows.is_some_and(|n| of.iter().all(|g| g.rows != n)) {
        return Err(Error::conflict("The refused rows changed since you looked. Look at them again."));
    }
    if of.iter().any(|g| g.for_all) {
        return Ok(None);
    }
    let (own, everywhere): (Vec<_>, Vec<_>) = of.into_iter().map(|g| g.said).unzip();
    let (mut own, mut everywhere) = (own.concat(), everywhere.concat());
    // Other words for the same rows, of which some may be missing from the latest files.
    let before: Option<(Option<Vec<String>>, Option<Vec<String>>)> =
        sqlx::query_as("SELECT seen, seen_everywhere FROM platform.move_reason WHERE move_id = $1 AND about = 'refused' AND key = $2 AND ended_at IS NULL")
            .bind(about.id)
            .bind(&body.key)
            .fetch_optional(db)
            .await?;
    if let Some((Some(was), Some(was_everywhere))) = before {
        own.extend(was);
        everywhere.extend(was_everywhere);
    }
    Ok(Some((own, everywhere)))
}

/// The line in the audit log about something done to a move. It names the club, so that it is found there too.
async fn noted(db: &mut PgConnection, actor: &Value, action: &str, id: Uuid, person: Option<Uuid>, before: Option<Value>, after: Option<Value>) -> Result<()> {
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM platform.move WHERE id = $1").bind(id).fetch_one(&mut *db).await?;
    let mut after = after.unwrap_or_else(|| json!({}));
    if let (Some(club), Some(told)) = (club, after.as_object_mut()) {
        told.insert("club_id".into(), json!(club));
    }
    audit(db, actor, action, ("move", id), person, before, Some(after)).await
}

/// The line in the audit log about a file that names people, written before anybody gets it.
async fn handed_out(db: &mut PgConnection, caller: &Caller, id: Uuid, file: &str, rows: Option<usize>) -> Result<()> {
    noted(db, &caller.actor(), "move.list_fetched", id, None, None, Some(json!({ "file": file, "count": rows }))).await
}

/// Keeps what somebody said about one thing in place of an earlier answer. `why` is what it is about, its key and the reason.
async fn explain(db: &mut PgConnection, id: Uuid, why: (&str, &str, &str), person: Option<Uuid>, actor: &Value, what: Value) -> Result<Uuid> {
    let (about, key, reason) = why;
    let new = Uuid::now_v7();
    sqlx::query("UPDATE platform.move_reason SET ended_at = now() WHERE move_id = $1 AND about = $2 AND key = $3 AND ended_at IS NULL")
        .bind(id)
        .bind(about)
        .bind(key)
        .execute(&mut *db)
        .await?;
    sqlx::query("INSERT INTO platform.move_reason (id, move_id, about, key, reason, actor) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(new)
        .bind(id)
        .bind(about)
        .bind(key)
        .bind(reason)
        .bind(actor)
        .execute(&mut *db)
        .await?;
    let person = match (about, person) {
        // Whoever pays is a person or a company, and only a person has a record of their own.
        ("payer", None) => sqlx::query_scalar("SELECT id FROM people.person WHERE id::text = $1").bind(key).fetch_optional(&mut *db).await?,
        _ => person,
    };
    let action = match about {
        "refused" => "move.refused_row_excused",
        "gone" => "move.missing_row_excused",
        "billing" => "move.bill_difference_excused",
        "payer" => "move.payer_excused",
        _ => "move.said_harbor_is_right",
    };
    noted(db, actor, action, id, person, None, Some(what)).await?;
    Ok(new)
}

/// The reasons of a move by their key. Those for records that are gone count for every move from the same system.
pub(crate) async fn reasons(db: &mut PgConnection, about: &MoveRow, what: &str) -> Result<std::collections::HashMap<String, (String, String)>> {
    let rows: Vec<(String, String, Value)> = sqlx::query_as(
        "SELECT r.key, r.reason, r.actor FROM platform.move_reason r JOIN platform.move m ON m.id = r.move_id
         WHERE r.about = $1 AND r.ended_at IS NULL AND (m.id = $2 OR m.source = $3 AND $1 = 'gone') ORDER BY m.id = $2",
    )
    .bind(what)
    .bind(about.id)
    .bind(&about.source)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(k, r, a)| (k, (r, a["name"].as_str().unwrap_or("Harbor").into()))).collect())
}

pub(crate) fn plain(v: impl ToString) -> String {
    let v = v.to_string();
    // A value starting like a formula would run when the file is opened in a spreadsheet.
    if v.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{v}") } else { v }
}

pub(crate) fn csv_file(name: &str, head: &[&str], rows: impl Iterator<Item = Vec<String>>) -> Result<Response> {
    let broken = |e: csv::Error| Error::Broken(e.into());
    let mut out = csv::Writer::from_writer(Vec::new());
    out.write_record(head).map_err(broken)?;
    for row in rows {
        out.write_record(row.into_iter().map(plain)).map_err(broken)?;
    }
    let bytes = out.into_inner().map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))?;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))], bytes)
        .into_response())
}

/// The plan of a move as a spreadsheet: every step with its dates, who does it and what proves it.
#[utoipa::path(get, path = "/v1/moves/{id}/plan.csv", operation_id = "movePlanFile", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn plan_file(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    let mut db = one_moment(&app.pool).await?;
    let about = one(&mut db, &caller, "imports.run", id).await?;
    let now = whole(&mut db, about).await?;
    let rows = now.steps.iter().zip(&now.dates).map(|(s, d)| {
        vec![d.from.to_string(), d.to.to_string(), s.title.clone(), s.who.clone(), s.todo.clone(), s.proof.clone(), s.state.clone(), s.evidence.clone()]
    });
    csv_file("moving-plan.csv", &["from", "to", "step", "who", "what to do", "what proves it", "state", "now"], rows)
}

/// Invented exports of an old system, dated today, to try a whole move with.
#[utoipa::path(get, path = "/v1/moves/example.zip", operation_id = "moveExample", tag = "Moving data", responses((status = 200, content_type = "application/zip", body = Vec<u8>)))]
pub async fn example_file(State(app): State<App>, caller: Caller) -> Result<Response> {
    caller.need("imports.run")?;
    let day = today(&mut *app.pool.acquire().await?, None).await?;
    let files = zip_up(&moving::example(day))?;
    Ok(([(header::CONTENT_TYPE, "application/zip"), (header::CONTENT_DISPOSITION, "attachment; filename=\"exports-to-try.zip\"")], files).into_response())
}
