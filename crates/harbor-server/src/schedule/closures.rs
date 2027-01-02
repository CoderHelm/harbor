//! Rooms that are closed or kept for the same reason: once or every week, one of them or the whole club.
//!
//! A closure makes a row in `bookings.space_hold` for each date in each of its rooms. Where something is in the way the row is not
//! made. The date is counted as missed, and tried again every day until it is over.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{By, Said, Site, begin, bookings, event, filled, lock_schedule, minutes, online, sessions, site, time, within};
use crate::app::App;
use crate::auth::Caller;
use crate::bulk;
use crate::bulk::actions::{ALREADY, Choice, Looked, Part, Seen};
use crate::change::{Answer, audit, expected_version};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

/// So far ahead dates are made. Weekly classes are made 8 weeks ahead when nobody says otherwise, so a closure is there before them.
const WEEKS: u64 = 12;
/// The most rooms in one closure.
const ROOMS: usize = 200;
/// How many of what is in the way are named.
const LISTED: usize = 50;
/// What is done to many rows at once, in `bulk::actions`.
pub const CLEAR: &str = "closures.clear";

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug, PartialEq)]
pub struct ClosureRoom {
    pub id: Uuid,
    pub name: String,
}

/// Something in a room at a time that should be closed.
#[derive(Serialize, ToSchema, Clone, Debug)]
pub struct ClosureConflict {
    pub id: Uuid,
    /// `session` for a class, or the kind of a hold: `rental`, `member` for one that a member booked, or another.
    pub kind: String,
    pub name: String,
    pub space_id: Uuid,
    pub space: String,
    pub starts_local: String,
    pub minutes: i32,
    /// Minutes the room is kept free before it, and after it.
    pub setup_minutes: i32,
    pub turnover_minutes: i32,
    /// People booked in it, or waiting.
    pub people: i64,
    /// Why it cannot be cancelled from here.
    pub cannot: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema, Clone, Debug)]
pub struct Closure {
    pub id: Uuid,
    pub club_id: Uuid,
    /// `upkeep`, `rental`, `own_use`, or a kind the club added.
    pub kind: String,
    pub kind_name: String,
    pub title: String,
    /// Monday is 1 and Sunday is 7. Empty is one stretch of time.
    pub weekdays: Vec<i32>,
    /// On the club's own clock. It stays that through every clock change, and so does the end.
    pub at_time: String,
    pub minutes: i32,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    /// Minutes the rooms are kept free before and after. What each room asks for when it is empty.
    pub setup_minutes: Option<i32>,
    pub turnover_minutes: Option<i32>,
    #[sqlx(json)]
    pub rooms: Vec<ClosureRoom>,
    /// The next day a room is closed.
    pub next_on: Option<NaiveDate>,
    /// Dates from now on that are closed, each room by itself.
    pub ahead: i64,
    /// Dates from now on that could not be closed, each room by itself. They are tried again every day.
    #[sqlx(skip)]
    pub missed: i64,
    /// What is in the way of those, the first 50.
    #[sqlx(skip)]
    pub in_the_way: Vec<ClosureConflict>,
    #[serde(skip)]
    made_through: Option<NaiveDate>,
    pub version: i32,
}

const CLOSURE: &str = "SELECT c.id, c.club_id, c.kind, k.name AS kind_name, c.title, c.weekdays, to_char(c.at_time, 'HH24:MI') AS at_time, c.minutes, c.starts_on, c.ends_on,
     c.setup_minutes, c.turnover_minutes, c.made_through, c.version,
     coalesce((SELECT jsonb_agg(jsonb_build_object('id', s.id, 'name', s.name) ORDER BY lower(s.name), s.id)
       FROM spaces.closure_room r JOIN bookings.space s ON s.id = r.space_id WHERE r.closure_id = c.id), '[]') AS rooms,
     h.next_on, coalesce(h.ahead, 0) AS ahead
   FROM spaces.closure c JOIN bookings.hold_kind k ON k.code = c.kind
   LEFT JOIN LATERAL (SELECT min(closure_date) AS next_on, count(*) AS ahead FROM bookings.space_hold WHERE closure_id = c.id AND removed_at IS NULL AND ends_at > now()) h ON true";

async fn one(db: &mut PgConnection, id: Uuid) -> Result<Closure> {
    sqlx::query_as(fixed(format!("{CLOSURE} WHERE c.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("closure"))
}

// ------------------------------------------------------------------ its dates

/// One date in one room that should be closed and is not.
#[derive(Clone, Copy, Debug)]
struct Want {
    space: Uuid,
    date: NaiveDate,
    stay: minutes::Stay,
}

impl Closure {
    fn weekly(&self) -> bool {
        !self.weekdays.is_empty()
    }

    /// The last day dates are made for now.
    fn through(&self, today: NaiveDate) -> NaiveDate {
        let last = today + Days::new(7 * WEEKS);
        self.ends_on.map_or(last, |e| if self.weekly() { e.min(last) } else { e })
    }

    /// Its days from today on, each with its start and end on the club's clock.
    fn days(&self, site: &Site, now: DateTime<Utc>) -> Result<Vec<(NaiveDate, DateTime<Utc>, DateTime<Utc>)>> {
        let at = time::read_clock("at_time", &self.at_time)?;
        let today = time::local(site.zone, now).date();
        let span = |date: NaiveDate| {
            let (starts, ends) = (date.and_time(at), date.and_time(at) + Duration::minutes(self.minutes.into()));
            let (starts, ends) = (time::moment(site.zone, starts), time::moment(site.zone, ends));
            // An hour that the clock jumps over is still an hour.
            (date, starts, if ends > starts { ends } else { starts + Duration::minutes(self.minutes.into()) })
        };
        if !self.weekly() {
            return Ok(if self.ends_on.is_some_and(|e| e < self.starts_on) { Vec::new() } else { vec![span(self.starts_on)] });
        }
        let dates = self.starts_on.max(today).iter_days().take_while(|d| *d <= self.through(today));
        Ok(dates.filter(|d| self.weekdays.contains(&time::weekday(*d))).map(span).filter(|d| d.2 > now).collect())
    }

    /// Minutes around it. Dates that follow each other without a gap cannot have any.
    fn around(&self, room: (i32, i32)) -> (i32, i32) {
        let (setup, turnover) = (self.setup_minutes.unwrap_or(room.0), self.turnover_minutes.unwrap_or(room.1));
        let next = |d: &i32| self.weekdays.contains(&(d % 7 + 1));
        if self.weekdays.iter().any(next) && self.minutes + setup + turnover > 23 * 60 { (0, 0) } else { (setup, turnover) }
    }

    /// The dates in the rooms that are open to be used and have no row yet. One that somebody opened again has one.
    async fn wants(&self, db: &mut PgConnection, site: &Site) -> Result<Vec<Want>> {
        let now = Utc::now();
        // One stretch that is over when it is entered is kept as a note. Nothing is tried again after its end.
        let days: Vec<_> = self.days(site, now)?.into_iter().filter(|d| d.2 > now || self.made_through.is_none()).collect();
        let rooms: Vec<(Uuid, i32, i32)> = sqlx::query_as(
            "SELECT s.id, s.setup_minutes, s.clearing_minutes FROM spaces.closure_room r JOIN bookings.space s ON s.id = r.space_id WHERE r.closure_id = $1 AND s.state = 'open' ORDER BY s.id",
        )
        .bind(self.id)
        .fetch_all(&mut *db)
        .await?;
        let done: Vec<(Uuid, NaiveDate)> =
            sqlx::query_as("SELECT space_id, closure_date FROM bookings.space_hold WHERE closure_id = $1").bind(self.id).fetch_all(&mut *db).await?;
        let done: HashSet<(Uuid, NaiveDate)> = done.into_iter().collect();
        let mut out = Vec::new();
        for (space, before, after) in rooms {
            let room = if self.kind == "upkeep" { (0, 0) } else { (before, after) };
            let (setup, turnover) = self.around(room);
            let free = days.iter().filter(|d| !done.contains(&(space, d.0)));
            out.extend(free.map(|&(date, starts, ends)| Want { space, date, stay: minutes::Stay { starts, ends, setup, turnover } }));
        }
        Ok(out)
    }

    /// With what is in the way of the dates it could not close.
    async fn with_missed(mut self, db: &mut PgConnection, caller: &Caller, site: &Site) -> Result<Self> {
        let wants = self.wants(db, site).await?;
        self.missed = wants.len() as i64;
        let may = caller.need_at("bookings.write", site.id).is_ok();
        self.in_the_way = found(db, &blockers(db, &wants).await?).await?.iter().take(LISTED).map(|f| f.said(site, may)).collect();
        Ok(self)
    }
}

/// Closes every date that is free, and answers with the dates it closed and those it could not. The caller holds the club's schedule.
async fn fill(tx: &mut PgConnection, by: &By, site: &Site, c: &Closure) -> Result<(Vec<Want>, Vec<Want>)> {
    let wants = c.wants(tx, site).await?;
    let mut rooms: BTreeMap<Uuid, Vec<Want>> = BTreeMap::new();
    for w in wants {
        rooms.entry(w.space).or_default().push(w);
    }
    let (mut made, mut missed) = (Vec::new(), Vec::new());
    for (space, its) in rooms {
        let Some(Want { stay, .. }) = its.first().copied() else { continue };
        let closed: Vec<NaiveDate> = sqlx::query_scalar(
            "INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at, setup_minutes, turnover_minutes, closure_id, closure_date)
             SELECT w.id, $1, $2, $3, w.starts, w.ends, $4, $5, $6, w.day FROM unnest($7::uuid[], $8::timestamptz[], $9::timestamptz[], $10::date[]) w (id, starts, ends, day)
             WHERE NOT EXISTS (SELECT 1 FROM bookings.space_use u WHERE u.live AND u.space_id = ANY (ARRAY(SELECT spaces.touching($1)))
               AND u.during && tstzrange(w.starts - make_interval(mins => $4), w.ends + make_interval(mins => $5)))
             RETURNING closure_date",
        )
        .bind(space)
        .bind(&c.kind)
        .bind(&c.title)
        .bind(stay.setup)
        .bind(stay.turnover)
        .bind(c.id)
        .bind(its.iter().map(|_| Uuid::now_v7()).collect::<Vec<_>>())
        .bind(its.iter().map(|w| w.stay.starts).collect::<Vec<_>>())
        .bind(its.iter().map(|w| w.stay.ends).collect::<Vec<_>>())
        .bind(its.iter().map(|w| w.date).collect::<Vec<_>>())
        .fetch_all(&mut *tx)
        .await
        .said()?;
        let closed: HashSet<NaiveDate> = closed.into_iter().collect();
        if !closed.is_empty() {
            event(tx, by, "space.held", ("space", space), 1, json!({ "club_id": site.id, "closure_id": c.id, "dates": closed.len() })).await?;
        }
        let (yes, no): (Vec<Want>, Vec<Want>) = its.into_iter().partition(|w| closed.contains(&w.date));
        made.extend(yes);
        missed.extend(no);
    }
    sqlx::query("UPDATE spaces.closure SET made_through = $2 WHERE id = $1").bind(c.id).bind(c.through(time::today(site.zone))).execute(tx).await?;
    Ok((made, missed))
}

/// Keeps every closure its weeks ahead, and tries again what was in use. The one waiting longest goes first.
pub async fn extend_all(app: &App, deadline: Option<Instant>) -> Result<bool> {
    let actor = By::harbor();
    let all: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, club_id FROM spaces.closure WHERE ends_on IS NULL OR ends_on + minutes / 1440 >= platform.today(club_id) ORDER BY made_through NULLS FIRST, id",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, club) in all {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
        let mut tx = app.pool.begin().await?;
        lock_schedule(&mut tx, club).await?;
        let (site, c) = (site(&mut tx, club).await?, one(&mut tx, id).await?);
        match fill(&mut tx, &actor, &site, &c).await {
            Ok(_) => tx.commit().await?,
            // One closure that fails must not stop the others.
            Err(e) => tracing::error!(closure = %id, error = %e, "the next dates of a closure could not be made"),
        }
    }
    Ok(true)
}

// ------------------------------------------------------------------ what is in the way

#[derive(FromRow, Clone, Debug)]
struct Found {
    id: Uuid,
    kind: String,
    name: String,
    space_id: Uuid,
    space: String,
    starts: DateTime<Utc>,
    ends: DateTime<Utc>,
    setup: i32,
    turnover: i32,
    /// The booking, when a member booked it.
    booking: Option<Uuid>,
    people: Vec<Uuid>,
    /// Another system runs it.
    theirs: bool,
}

impl Found {
    fn cannot(&self, may_book: bool) -> Option<&'static str> {
        match self.kind.as_str() {
            _ if self.ends <= Utc::now() => Some("It is over."),
            "session" if self.theirs => Some("It is still kept in another system. Cancel it there."),
            "session" => None,
            online::KIND if may_book => None,
            online::KIND => Some("Your role does not let you cancel what members booked."),
            "rental" => Some("It is rented out. Settle it with whoever rents it, and open the room there."),
            _ => Some("The room is kept for this already."),
        }
    }

    fn said(&self, site: &Site, may_book: bool) -> ClosureConflict {
        ClosureConflict {
            id: self.id,
            kind: self.kind.clone(),
            name: self.name.clone(),
            space_id: self.space_id,
            space: self.space.clone(),
            starts_local: time::write(site.zone, self.starts),
            minutes: (self.ends - self.starts).num_minutes() as i32,
            setup_minutes: self.setup,
            turnover_minutes: self.turnover,
            people: self.people.len() as i64,
            cannot: self.cannot(may_book).map(str::to_string),
        }
    }
}

/// What fills the rooms on these dates, or others that share a part of their floor.
async fn blockers(db: &mut PgConnection, wants: &[Want]) -> Result<Vec<Uuid>> {
    if wants.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT u.source_id FROM unnest($1::uuid[], $2::timestamptz[], $3::timestamptz[]) w (space, starts, ends) CROSS JOIN LATERAL spaces.touching(w.space) t (id)
         JOIN bookings.space_use u ON u.space_id = t.id AND u.live AND u.during && tstzrange(w.starts, w.ends)",
    )
    .bind(wants.iter().map(|w| w.space).collect::<Vec<_>>())
    .bind(wants.iter().map(|w| w.stay.from()).collect::<Vec<_>>())
    .bind(wants.iter().map(|w| w.stay.to()).collect::<Vec<_>>())
    .fetch_all(db)
    .await?)
}

/// What these are, in the order of time.
async fn found(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Found>> {
    let sql = format!(
        "SELECT u.source_id AS id, CASE WHEN s.id IS NULL THEN h.kind ELSE 'session' END AS kind, coalesce(s.title, o.name, a.name, h.title, '') AS name, sp.id AS space_id, sp.name AS space,
           coalesce(s.starts_at, h.starts_at) AS starts, coalesce(s.ends_at, h.ends_at) AS ends, coalesce(s.setup_minutes, h.setup_minutes) AS setup,
           coalesce(s.turnover_minutes, h.turnover_minutes) AS turnover, b.id AS booking,
           CASE WHEN b.id IS NULL THEN ARRAY(SELECT person_id FROM bookings.booking WHERE session_id = s.id AND state IN ('booked', 'waiting')) ELSE ARRAY[b.person_id] END AS people,
           s.id IS NOT NULL AND {} AS theirs
         FROM bookings.space_use u JOIN bookings.space sp ON sp.id = u.space_id LEFT JOIN bookings.session s ON s.id = u.source_id LEFT JOIN bookings.activity a ON a.id = s.activity_id
         LEFT JOIN bookings.offering o ON o.id = s.offering_id LEFT JOIN bookings.space_hold h ON h.id = u.source_id LEFT JOIN spaces.booking b ON b.hold_id = h.id AND b.ended_at IS NULL
         WHERE u.live AND u.source_id = ANY($1) ORDER BY starts, u.source_id",
        sessions::kept_there()
    );
    Ok(sqlx::query_as(fixed(sql)).bind(ids).fetch_all(db).await?)
}

/// What is asked of `closures.clear`.
#[derive(Serialize, Deserialize)]
struct Clearing {
    closure_id: Uuid,
    /// Told to everybody who was booked.
    reason: String,
}

async fn clearing(db: &mut PgConnection, caller: &Caller, set: &Value) -> Result<(Closure, Site, String)> {
    let asked: Clearing = serde_json::from_value(set.clone()).map_err(|_| Error::invalid("set", "Send closure_id and the reason."))?;
    let c = one(db, asked.closure_id).await?;
    caller.need_of("schedule.write", c.club_id, "closure")?;
    let site = site(db, c.club_id).await?;
    Ok((c, site, filled("reason", &asked.reason)?))
}

/// Which classes and bookings in the way of a closure can be cancelled.
pub async fn look(db: &mut PgConnection, caller: &Caller, choice: Choice<'_>) -> Result<Looked> {
    let (c, site, _) = clearing(db, caller, choice.set).await?;
    let wants = c.wants(db, &site).await?;
    let its: HashSet<Uuid> = blockers(db, &wants).await?.into_iter().collect();
    let all = found(db, &choice.ids.iter().copied().filter(|id| its.contains(id)).collect::<Vec<_>>()).await?;
    let may = caller.need_at("bookings.write", site.id).is_ok();
    let seen = |id: Uuid| match all.iter().find(|f| f.id == id) {
        Some(f) => Seen {
            id,
            name: f.name.clone(),
            detail: Some(format!("{}, {}", f.space, time::say(site.zone, f.starts, f.ends))),
            was: None,
            value: None,
            note: None,
            cannot: f.cannot(may).map(|why| (f.kind.clone(), why.to_string())),
        },
        None => {
            let gone = Some((ALREADY.to_string(), "It is not in the way any more".to_string()));
            Seen { id, name: "Not in the way".into(), detail: None, was: None, value: None, note: None, cannot: gone }
        }
    };
    Ok(Looked { rows: choice.ids.iter().map(|id| seen(*id)).collect(), effect: Vec::new() })
}

/// Cancels them by the same ways as one alone, and closes the rooms in their place. Whoever had several classes among them gets one message about all.
pub async fn clear(tx: &mut PgConnection, caller: &Caller, choice: Choice<'_>, part: Part) -> Result<()> {
    let club = clearing(tx, caller, choice.set).await?.1.id;
    lock_schedule(tx, club).await?;
    let (c, site, reason) = clearing(tx, caller, choice.set).await?;
    let set = Uuid::now_v7();
    let by = By::of(caller).at_once(set);
    let mut ids = choice.ids.to_vec();
    ids.sort();
    let all: BTreeMap<Uuid, Option<Uuid>> = found(tx, &ids).await?.into_iter().map(|f| (f.id, f.booking)).collect();
    let mut classes = 0;
    for (id, booking) in all {
        if let Some(booking) = booking {
            online::call_off(tx, &by, booking, Some(&reason)).await?;
            continue;
        }
        let s = sessions::held(tx, &by, id).await?;
        sessions::call_off(tx, &by, &s, &reason, Some(sessions::Heard { part_of: Some(set) })).await?;
        classes += 1;
        let about = json!({ "name": s.name, "starts_local": s.starts_local, "reason": reason, "booked": s.taken, "waiting": s.waiting, "part_of": part.of, "count": part.count });
        audit(tx, &by, "session.cancelled", ("session", id), None, None, Some(about)).await?;
    }
    bookings::tell_together(tx, &by, false).await?;
    if classes > 0 {
        // Coaches hear of all of theirs in one message.
        event(tx, &by, "cover.settled", ("settling", set), 1, json!({ "part_of": set, "count": classes })).await?;
    }
    fill(tx, &by, &site, &c).await?;
    Ok(())
}

// ------------------------------------------------------------------ by staff

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ClosureFind {
    pub club_id: Uuid,
}

/// The closures of a club that are not over, the next one first. Times kept by a single hold are only in the schedule.
#[utoipa::path(get, path = "/v1/schedule/closures", operation_id = "listClosures", tag = "Schedule", params(ClosureFind), responses((status = 200, body = [Closure])))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<ClosureFind>) -> Result<Json<Vec<Closure>>> {
    caller.need_at("schedule.read", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let site = site(&mut db, q.club_id).await?;
    let sql = format!(
        "{CLOSURE} WHERE c.club_id = $1 AND (c.ends_on IS NULL OR c.ends_on + c.minutes / 1440 >= platform.today(c.club_id)) ORDER BY h.next_on NULLS LAST, c.at_time, c.id"
    );
    let all: Vec<Closure> = sqlx::query_as(fixed(sql)).bind(q.club_id).fetch_all(&mut *db).await?;
    let mut out = Vec::with_capacity(all.len());
    for c in all {
        out.push(c.with_missed(&mut db, &caller, &site).await?);
    }
    // One stretch whose rooms were all opened again is no closure any more.
    out.retain(|c| c.weekly() || c.ahead + c.missed > 0);
    Ok(Json(out))
}

/// What a closure did, or would do. Dates are counted for each room by itself.
#[derive(Serialize, ToSchema, Default)]
pub struct ClosureResult {
    /// Empty when this was only a look.
    pub closure: Option<Closure>,
    pub closed: i64,
    /// Dates that were closed and are open again.
    pub opened: i64,
    /// Dates that could not be closed, because something is in the way.
    pub missed: i64,
    /// On how many days a room is closed.
    pub days: i64,
    /// What is in the way: classes, what members booked, rentals, and all else.
    pub classes: i64,
    pub bookings: i64,
    pub rentals: i64,
    pub others: i64,
    /// How many of them can be cancelled from here, and how many people are in those.
    pub can_cancel: i64,
    pub people: i64,
    /// The first 50 of them.
    pub in_the_way: Vec<ClosureConflict>,
    /// The work of cancelling them, to be followed at `/v1/jobs/{id}`. The rooms close as it goes on.
    pub job_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize, ToSchema, Clone)]
pub struct NewClosure {
    pub club_id: Uuid,
    /// The rooms, 200 at most. A part of a floor is left out when the whole floor is among them.
    pub space_ids: Vec<Uuid>,
    /// `upkeep`, `rental`, `own_use`, or a kind the club added.
    pub kind: String,
    pub title: String,
    /// The days of the week it comes back on, Monday is 1. Without any it is one stretch of time.
    #[serde(default)]
    pub weekdays: Vec<i32>,
    /// On the club's own clock, such as `06:00`.
    pub at_time: String,
    /// On the club's own clock as well: 1440 is until the same time the next day. At most a day when it comes back every week, and 60 days when it does not.
    pub minutes: i32,
    pub starts_on: NaiveDate,
    /// The last day it comes back on. Left out, it goes on.
    #[serde(default)]
    pub ends_on: Option<NaiveDate>,
    /// Minutes to keep the rooms free before and after. What each room asks for when these are left out, and none for `upkeep`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turnover_minutes: Option<i32>,
    /// Cancel the classes and the bookings by members that are in the way. Without it the rooms close around them.
    #[serde(default)]
    pub cancel: bool,
    /// Told to everybody who was booked. Needed to cancel.
    #[serde(default)]
    pub reason: Option<String>,
    /// Only say what would happen.
    #[serde(default)]
    pub dry_run: bool,
}

/// Checks what was sent and puts it in order: the days, the last day of one stretch, and the rooms without parts of another.
async fn checked(tx: &mut PgConnection, n: &mut NewClosure) -> Result<()> {
    n.title = filled("title", &n.title)?;
    time::read_clock("at_time", &n.at_time)?;
    minutes::allowed(n.setup_minutes, n.turnover_minutes)?;
    let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bookings.hold_kind WHERE code = $1)").bind(&n.kind).fetch_one(&mut *tx).await?;
    if !known || n.kind == online::KIND {
        return Err(Error::invalid("kind", "There is no such kind of hold."));
    }
    if n.weekdays.is_empty() {
        within("minutes", n.minutes, 5, 60 * 24 * 60)?;
        n.ends_on = Some(n.starts_on);
    } else {
        n.weekdays = super::patterns::weekdays(&n.weekdays)?;
        within("minutes", n.minutes, 5, 1440)?;
    }
    n.space_ids = rooms(tx, n.club_id, &n.space_ids).await?;
    Ok(())
}

async fn rooms(tx: &mut PgConnection, club: Uuid, asked: &[Uuid]) -> Result<Vec<Uuid>> {
    let asked: BTreeSet<Uuid> = asked.iter().copied().collect();
    if asked.is_empty() || asked.len() > ROOMS {
        return Err(Error::invalid("space_ids", format!("Choose between 1 and {ROOMS} rooms.")));
    }
    let asked: Vec<Uuid> = asked.into_iter().collect();
    let here: i64 =
        sqlx::query_scalar("SELECT count(*) FROM bookings.space WHERE id = ANY($1) AND club_id = $2").bind(&asked).bind(club).fetch_one(&mut *tx).await?;
    if here != asked.len() as i64 {
        return Err(Error::invalid("space_ids", "There is no such space at this club."));
    }
    let inside: Vec<Uuid> =
        sqlx::query_scalar("SELECT space_id FROM spaces.part WHERE space_id = ANY($1) AND floor_id = ANY($1)").bind(&asked).fetch_all(&mut *tx).await?;
    let kept: Vec<Uuid> = asked.into_iter().filter(|id| !inside.contains(id)).collect();
    let meet: Option<(String, String, String)> = sqlx::query_as(
        "SELECT a.name, b.name, f.name FROM spaces.piece p JOIN spaces.piece q ON q.piece_id = p.piece_id JOIN bookings.space a ON a.id = p.space_id
         JOIN bookings.space b ON b.id = q.space_id JOIN bookings.space f ON f.id = p.floor_id
         WHERE p.space_id = ANY($1) AND q.space_id = ANY($1) AND (lower(a.name), a.id) < (lower(b.name), b.id) ORDER BY 1, 2 LIMIT 1",
    )
    .bind(&kept)
    .fetch_optional(tx)
    .await?;
    match meet {
        Some((a, b, whole)) => Err(Error::invalid("space_ids", format!("{a} and {b} share a part of the floor. Choose {whole}, or only one of the two."))),
        None => Ok(kept),
    }
}

/// Fills the dates and says what came of it. With `cancel` the work of cancelling what is in the way is put down, and goes on after the commit.
async fn carry_out(tx: &mut PgConnection, caller: &Caller, (by, site, c): (&By, &Site, &Closure), cancel: Option<&str>) -> Result<(ClosureResult, usize)> {
    let (made, missed) = fill(tx, by, site, c).await?;
    let ways = blockers(tx, &missed).await?;
    let all = found(tx, &ways).await?;
    let may = caller.need_at("bookings.write", site.id).is_ok();
    let can: Vec<&Found> = all.iter().filter(|f| f.cannot(may).is_none()).collect();
    let of = |kind: &str| all.iter().filter(|f| f.kind == kind).count() as i64;
    let (classes, bookings, rentals) = (of("session"), of(online::KIND), of("rental"));
    let mut out = ClosureResult {
        closed: made.len() as i64,
        missed: missed.len() as i64,
        days: made.iter().map(|w| w.date).collect::<HashSet<_>>().len() as i64,
        classes,
        bookings,
        rentals,
        others: all.len() as i64 - classes - bookings - rentals,
        can_cancel: can.len() as i64,
        people: can.iter().flat_map(|f| &f.people).collect::<HashSet<_>>().len() as i64,
        in_the_way: all.iter().take(LISTED).map(|f| f.said(site, may)).collect(),
        ..Default::default()
    };
    let rows: Vec<(Uuid, String)> = if cancel.is_some() { can.iter().map(|f| (f.id, f.name.clone())).collect() } else { Vec::new() };
    if let Some(reason) = cancel.filter(|_| !rows.is_empty()) {
        let set = json!(Clearing { closure_id: c.id, reason: reason.to_string() });
        out.job_id = Some(bulk::put_down(tx, caller, CLEAR, &set, &rows).await?);
    }
    Ok((out, rows.len()))
}

/// The reason, when something is to be cancelled.
fn reason(cancel: bool, reason: &Option<String>, dry_run: bool) -> Result<Option<String>> {
    if cancel && !dry_run { filled("reason", reason.as_deref().unwrap_or_default()).map(Some) } else { Ok(None) }
}

/// Close rooms once or every week. With `dry_run` nothing is saved, and the answer says what is in the way.
#[utoipa::path(post, path = "/v1/schedule/closures", operation_id = "addClosure", tag = "Schedule", request_body = NewClosure,
    responses((status = 200, description = "What it would do", body = ClosureResult), (status = 201, body = ClosureResult), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, mut headers: HeaderMap, body: Sent<NewClosure>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(mut body) = body?;
    caller.need_at("schedule.write", body.club_id)?;
    let why = reason(body.cancel, &body.reason, body.dry_run)?;
    if body.dry_run {
        headers.remove("idempotency-key");
    }
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/schedule/closures");
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    lock_schedule(tx, body.club_id).await?;
    let site = site(tx, body.club_id).await?;
    checked(tx, &mut body).await?;
    if body.ends_on.is_some_and(|e| e < body.starts_on) {
        return Err(Error::invalid("ends_on", "This is before the first day."));
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO spaces.closure (id, club_id, kind, title, weekdays, at_time, minutes, starts_on, ends_on, setup_minutes, turnover_minutes)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id)
    .bind(site.id)
    .bind(&body.kind)
    .bind(&body.title)
    .bind(&body.weekdays)
    .bind(time::read_clock("at_time", &body.at_time)?)
    .bind(body.minutes)
    .bind(body.starts_on)
    .bind(body.ends_on)
    .bind(body.setup_minutes)
    .bind(body.turnover_minutes)
    .execute(&mut **tx)
    .await?;
    set_rooms(tx, id, &body.space_ids).await?;
    let c = one(tx, id).await?;
    let (mut out, cancels) = carry_out(tx, &caller, (&actor, &site, &c), why.as_deref()).await?;
    if body.dry_run {
        return Answer::new(StatusCode::OK, 0, &out);
    }
    let c = one(tx, id).await?;
    audit(tx, &actor, "closure.added", ("closure", id), None, None, Some(noted(&c))).await?;
    event(tx, &actor, "closure.created", ("closure", id), 1, json!({ "club_id": site.id })).await?;
    let (version, job) = (c.version, out.job_id);
    out.closure = Some(c.with_missed(tx, &caller, &site).await?);
    let answer = change.finish(&app, Answer::new(StatusCode::CREATED, version, &out)?).await?;
    if let Some(job) = job {
        bulk::begin(&app, job, cancels).await?;
    }
    Ok(answer)
}

/// A closure as the activity log keeps it.
fn noted(c: &Closure) -> Value {
    let rooms: Vec<&str> = c.rooms.iter().map(|r| r.name.as_str()).collect();
    json!({
        "title": c.title, "kind": c.kind, "rooms": rooms, "weekdays": c.weekdays, "at_time": c.at_time, "minutes": c.minutes, "starts_on": c.starts_on, "ends_on": c.ends_on,
        "setup_minutes": c.setup_minutes, "turnover_minutes": c.turnover_minutes,
    })
}

async fn set_rooms(tx: &mut PgConnection, closure: Uuid, rooms: &[Uuid]) -> Result<()> {
    sqlx::query("DELETE FROM spaces.closure_room WHERE closure_id = $1 AND space_id <> ALL($2)").bind(closure).bind(rooms).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO spaces.closure_room (closure_id, space_id) SELECT $1, id FROM unnest($2::uuid[]) r (id) ON CONFLICT DO NOTHING")
        .bind(closure)
        .bind(rooms)
        .execute(tx)
        .await?;
    Ok(())
}

/// Only the fields you send are changed, for the dates from a day on.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
pub struct ClosureChange {
    /// The first day the change is for. What was closed before it stays. For one stretch of time it is the day it begins.
    pub from: NaiveDate,
    pub space_ids: Option<Vec<Uuid>>,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub weekdays: Option<Vec<i32>>,
    pub at_time: Option<String>,
    pub minutes: Option<i32>,
    /// The last day it comes back on. Empty is without an end. The dates after it are open again. One stretch of time has none:
    /// a day before it begins opens its rooms again.
    pub ends_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turnover_minutes: Option<i32>,
    /// Cancel the classes and the bookings by members that are in the way. Without it the rooms close around them.
    #[serde(default)]
    pub cancel: bool,
    /// Told to everybody who was booked. Needed to cancel.
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

/// Change a closure from a day on, or end it with `ends_on`. Needs `If-Match`. With `dry_run` nothing is saved. Dates that could not be closed are tried again.
#[utoipa::path(patch, path = "/v1/schedule/closures/{id}", operation_id = "changeClosure", tag = "Schedule", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ClosureChange,
    responses((status = 200, body = ClosureResult), (status = 404, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, mut headers: HeaderMap, body: Sent<ClosureChange>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let why = reason(body.cancel, &body.reason, body.dry_run)?;
    if body.dry_run {
        headers.remove("idempotency-key");
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PATCH /v1/schedule/closures/{id} {expected}"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let club = one(tx, id).await?.club_id;
    caller.need_of("schedule.write", club, "closure")?;
    lock_schedule(tx, club).await?;
    let (site, before) = (site(tx, club).await?, one(tx, id).await?);
    if before.version != expected {
        return Err(Error::stale());
    }
    let today = time::today(site.zone);
    let ends_on = match body.ends_on.as_deref() {
        None => before.ends_on.filter(|_| before.weekly()),
        Some("") => None,
        Some(day) => Some(day.parse::<NaiveDate>().map_err(|_| Error::invalid("ends_on", "Send a day such as 2030-01-31."))?),
    };
    let had: Vec<Uuid> = before.rooms.iter().map(|r| r.id).collect();
    let mut new = NewClosure {
        club_id: club,
        space_ids: body.space_ids.clone().unwrap_or_else(|| had.clone()),
        kind: body.kind.clone().unwrap_or_else(|| before.kind.clone()),
        title: body.title.clone().unwrap_or_else(|| before.title.clone()),
        weekdays: body.weekdays.clone().unwrap_or_else(|| before.weekdays.clone()),
        at_time: body.at_time.clone().unwrap_or_else(|| before.at_time.clone()),
        minutes: body.minutes.unwrap_or(before.minutes),
        starts_on: body.from,
        ends_on,
        setup_minutes: body.setup_minutes.or(before.setup_minutes),
        turnover_minutes: body.turnover_minutes.or(before.turnover_minutes),
        cancel: body.cancel,
        reason: None,
        dry_run: body.dry_run,
    };
    checked(tx, &mut new).await?;
    let weekly = !new.weekdays.is_empty();
    if !weekly && ends_on.is_some_and(|e| e < new.starts_on) {
        new.ends_on = ends_on;
    }
    if weekly {
        // Nothing may be left out between the last date there is and the first of the change.
        if before.made_through.is_some_and(|m| before.weekly() && before.ends_on != before.made_through && body.from > m) {
            return Err(Error::invalid("from", format!("Choose a day in the next {WEEKS} weeks.")));
        }
        new.starts_on = body.from.max(before.starts_on).max(today);
    }
    let when = |c: &Closure| (c.kind.clone(), c.weekdays.clone(), c.at_time.clone(), c.minutes, c.setup_minutes, c.turnover_minutes);
    let asked = (new.kind.clone(), new.weekdays.clone(), new.at_time.clone(), new.minutes, new.setup_minutes, new.turnover_minutes);
    let moved = when(&before) != asked || (!weekly && new.starts_on != before.starts_on);
    // A change of the time or the rooms begins on its day. Without one, the dates before it that could not be closed are still wanted.
    let other = new.space_ids.iter().collect::<HashSet<_>>() != had.iter().collect::<HashSet<_>>();
    let starts_on = if moved || other || !weekly { new.starts_on } else { before.starts_on };
    sqlx::query(
        "UPDATE spaces.closure SET kind = $2, title = $3, weekdays = $4, at_time = $5, minutes = $6, starts_on = $7, ends_on = $8, setup_minutes = $9, turnover_minutes = $10,
           made_through = NULL, version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&new.kind)
    .bind(&new.title)
    .bind(&new.weekdays)
    .bind(time::read_clock("at_time", &new.at_time)?)
    .bind(new.minutes)
    .bind(starts_on)
    .bind(new.ends_on)
    .bind(new.setup_minutes)
    .bind(new.turnover_minutes)
    .execute(&mut **tx)
    .await?;
    set_rooms(tx, id, &new.space_ids).await?;
    // They leave the closure as well, so that the same date can be made again.
    let opened: Vec<(Uuid,)> = sqlx::query_as(
        "UPDATE bookings.space_hold SET removed_at = now(), closure_id = NULL, version = version + 1
         WHERE closure_id = $1 AND removed_at IS NULL AND ends_at > now()
           AND (closure_date > $6 OR (closure_date >= $2 OR NOT $3) AND ($4 OR space_id <> ALL($5))) RETURNING space_id",
    )
    .bind(id)
    .bind(new.starts_on)
    .bind(before.weekly())
    .bind(moved)
    .bind(&new.space_ids)
    .bind(new.ends_on)
    .fetch_all(&mut **tx)
    .await?;
    for space in opened.iter().map(|o| o.0).collect::<BTreeSet<_>>() {
        event(tx, &actor, "space.freed", ("space", space), 2, json!({ "club_id": club, "closure_id": id })).await?;
    }
    sqlx::query(
        "UPDATE bookings.space_hold SET title = $2, version = version + 1 WHERE closure_id = $1 AND removed_at IS NULL AND ends_at > now() AND title <> $2",
    )
    .bind(id)
    .bind(&new.title)
    .execute(&mut **tx)
    .await?;
    let c = one(tx, id).await?;
    let (mut out, cancels) = carry_out(tx, &caller, (&actor, &site, &c), why.as_deref()).await?;
    out.opened = opened.len() as i64;
    if body.dry_run {
        return Answer::new(StatusCode::OK, before.version, &out);
    }
    let after = one(tx, id).await?;
    let (old, mut now) = super::differences(&noted(&before), &noted(&after))?;
    now["title"] = json!(after.title);
    audit(tx, &actor, "closure.changed", ("closure", id), None, Some(old), Some(now)).await?;
    event(tx, &actor, "closure.updated", ("closure", id), after.version, json!({ "club_id": club, "from": body.from })).await?;
    let (version, job) = (after.version, out.job_id);
    out.closure = Some(after.with_missed(tx, &caller, &site).await?);
    let answer = change.finish(&app, Answer::new(StatusCode::OK, version, &out)?).await?;
    if let Some(job) = job {
        bulk::begin(&app, job, cancels).await?;
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weekly(at_time: &str, minutes: i32, weekdays: &[i32]) -> Closure {
        Closure {
            id: Uuid::nil(),
            club_id: Uuid::nil(),
            kind: "own_use".into(),
            kind_name: "Own use".into(),
            title: "Deep clean".into(),
            weekdays: weekdays.to_vec(),
            at_time: at_time.into(),
            minutes,
            starts_on: "2030-01-01".parse().unwrap(),
            ends_on: None,
            setup_minutes: None,
            turnover_minutes: None,
            rooms: Vec::new(),
            next_on: None,
            ahead: 0,
            missed: 0,
            in_the_way: Vec::new(),
            made_through: None,
            version: 1,
        }
    }

    fn times(c: &Closure, now: &str) -> Vec<String> {
        let ny = Site { id: Uuid::nil(), name: "Harbour".into(), zone: time::zone("America/New_York").unwrap(), currency: "USD".into() };
        let days = c.days(&ny, now.parse().unwrap()).unwrap();
        days.iter().map(|(date, a, b)| format!("{date} {} to {} UTC", a.format("%H:%M"), b.format("%H:%M"))).collect()
    }

    #[test]
    fn it_stays_at_the_same_time_through_both_changes_of_the_clock() {
        // Sundays. New York goes forward on March 10, 2030 and back on November 3.
        let c = weekly("06:00", 120, &[7]);
        assert_eq!(times(&c, "2030-03-02T00:00:00Z")[..3], ["2030-03-03 11:00 to 13:00 UTC", "2030-03-10 10:00 to 12:00 UTC", "2030-03-17 10:00 to 12:00 UTC"]);
        assert_eq!(times(&c, "2030-10-26T12:00:00Z")[..2], ["2030-10-27 10:00 to 12:00 UTC", "2030-11-03 11:00 to 13:00 UTC"]);
        // A whole day ends where the next one begins, with 23 hours or 25. An hour that is not there is still an hour.
        assert_eq!(times(&weekly("00:00", 1440, &[7]), "2030-03-08T12:00:00Z")[0], "2030-03-10 05:00 to 04:00 UTC");
        assert_eq!(times(&weekly("00:00", 1440, &[7]), "2030-11-01T12:00:00Z")[0], "2030-11-03 04:00 to 05:00 UTC");
        assert_eq!(times(&weekly("02:00", 60, &[7]), "2030-03-08T12:00:00Z")[0], "2030-03-10 07:00 to 08:00 UTC");
    }

    #[test]
    fn dates_are_made_twelve_weeks_ahead_and_not_after_the_last_day() {
        let mut c = weekly("06:00", 60, &[1, 3]);
        assert_eq!(times(&c, "2030-01-07T12:00:00Z").len(), 24);
        c.ends_on = Some("2030-01-16".parse().unwrap());
        // Today's is over at 07:00 in New York, which is 12:00.
        assert_eq!(times(&c, "2030-01-07T11:59:00Z").len(), 4);
        assert_eq!(times(&c, "2030-01-07T12:00:00Z").len(), 3);
    }

    #[test]
    fn days_without_a_gap_between_them_have_no_minutes_around_them() {
        assert_eq!(weekly("00:00", 1440, &[1, 2]).around((10, 15)), (0, 0));
        assert_eq!(weekly("00:00", 1440, &[7, 1]).around((10, 15)), (0, 0));
        assert_eq!(weekly("00:00", 1440, &[1, 3]).around((10, 15)), (10, 15));
        assert_eq!(weekly("06:00", 60, &[1, 2]).around((10, 15)), (10, 15));
    }
}
