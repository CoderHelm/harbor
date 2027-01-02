//! Sessions: the dated entries of the timetable.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::minutes::{self, Stay};
use super::uncovered::{self, SettleSet};
use super::{
    By, Said, Site, begin, bookings, changed, changed_id, differences, event, filled, instructors, lock_instructors, lock_schedule, optional, programs, site,
    time, within,
};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, audit};
use crate::db::fixed;
use crate::error::{BlockedBy, Error, Problem, Result, Sent};
use crate::moves::owner;
use crate::zones;

/// Someone who teaches a session.
#[derive(Serialize, Deserialize, ToSchema, Clone, Debug, PartialEq)]
pub struct Teaching {
    pub instructor_id: Uuid,
    pub name: String,
    /// `lead`, `assistant` or `cover`.
    pub role: String,
    /// Why somebody without a current qualification was put on it.
    pub reason: Option<String>,
    /// An open request for someone else to take it.
    pub cover_id: Option<Uuid>,
    /// They are away then. They stay on the class until somebody takes it over. Always false on a weekly pattern.
    pub away: bool,
}

#[derive(Serialize, FromRow, ToSchema, Clone, Debug)]
#[schema(as = ClassSession)]
pub struct Session {
    pub id: Uuid,
    pub activity_id: Uuid,
    pub group_id: Uuid,
    pub kind: String,
    pub name: String,
    pub club_id: Uuid,
    pub space_id: Option<Uuid>,
    pub space: Option<String>,
    pub pattern_id: Option<Uuid>,
    pub offering_id: Option<Uuid>,
    pub part_id: Option<Uuid>,
    pub title: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    /// The start as the club's clock shows it, such as `2030-01-31T18:00`.
    pub starts_local: String,
    pub on_date: NaiveDate,
    pub minutes: i32,
    /// Minutes the room is kept free before it, to set it up.
    pub setup_minutes: i32,
    /// Minutes the room is kept free after it.
    pub turnover_minutes: i32,
    pub capacity: i32,
    pub waitlist_size: i32,
    pub taken: i32,
    pub waiting: i32,
    /// `planned`, `published` or `cancelled`.
    pub state: String,
    pub cancel_reason: Option<String>,
    pub note: Option<String>,
    pub home_team_id: Option<Uuid>,
    pub away_team_id: Option<Uuid>,
    pub home_score: Option<i32>,
    pub away_score: Option<i32>,
    /// Someone has to teach it. A game or open time needs nobody.
    pub needs_coach: bool,
    /// It needs a coach and nobody who leads it is there: nobody was put on it, or whoever was is away.
    pub uncovered: bool,
    #[schema(value_type = Vec<Teaching>)]
    pub staff: sqlx::types::Json<Vec<Teaching>>,
    pub version: i32,
}

pub const SESSION: &str = "SELECT s.id, s.activity_id, a.group_id, a.kind, coalesce(s.title, o.name, a.name) AS name, s.club_id, s.space_id, sp.name AS space, s.pattern_id,
     s.offering_id, s.part_id, s.title, s.starts_at, s.ends_at, to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local, s.on_date,
     (extract(epoch FROM s.ends_at - s.starts_at) / 60)::int AS minutes, s.setup_minutes, s.turnover_minutes, s.capacity, s.waitlist_size, s.taken, s.waiting, s.state,
     s.cancel_reason, s.note, s.home_team_id, s.away_team_id, s.home_score, s.away_score, s.version,
     s.home_team_id IS NULL AND (a.kind NOT IN ('league', 'open_time') OR a.qualification_id IS NOT NULL) AS needs_coach,
     s.state <> 'cancelled' AND NOT t.led AND s.home_team_id IS NULL AND (a.kind NOT IN ('league', 'open_time') OR a.qualification_id IS NOT NULL) AS uncovered, t.staff
   FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id JOIN platform.club c ON c.id = s.club_id
   LEFT JOIN bookings.space sp ON sp.id = s.space_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
   CROSS JOIN LATERAL (SELECT coalesce(bool_or(st.role <> 'assistant' AND NOT w.away), false) AS led,
       coalesce(jsonb_agg(jsonb_build_object('instructor_id', i.id, 'name', i.name, 'role', st.role, 'reason', st.reason, 'away', w.away,
         'cover_id', (SELECT id FROM bookings.cover_request WHERE staff_id = st.id AND state = 'open')) ORDER BY st.role = 'assistant', st.created_at, st.id), '[]') AS staff
     FROM bookings.session_staff st JOIN bookings.instructor i ON i.id = st.instructor_id
     CROSS JOIN LATERAL (SELECT bookings.is_away(st.instructor_id, s.starts_at, s.ends_at) AS away) w WHERE st.session_id = s.id AND st.removed_at IS NULL) t";

pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<Session> {
    sqlx::query_as(fixed(format!("{SESSION} WHERE s.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("session"))
}

/// The session, held so that nobody else books or changes it until this is done.
/// Every change to a session or to its bookings starts here.
pub async fn held(tx: &mut PgConnection, by: &By, id: Uuid) -> Result<Session> {
    sqlx::query("SELECT 1 FROM bookings.session WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await?;
    changeable(tx, by, id).await
}

/// The session, when it may be changed here. Whoever goes on to change it holds it first.
pub async fn changeable(tx: &mut PgConnection, by: &By, id: Uuid) -> Result<Session> {
    let s = one(tx, id).await?;
    may_change(tx, by, &s).await?;
    Ok(s)
}

/// Refuses a session that another system still runs. The caller holds it.
pub async fn may_change(tx: &mut PgConnection, by: &By, s: &Session) -> Result<()> {
    may_write(tx, by, s.club_id, s.activity_id, s.pattern_id).await?;
    if !by.quiet {
        let sql = format!(
            "SELECT e.system FROM bookings.session s JOIN bookings.external_ref e ON e.kind = 'session' AND e.record_id = s.id WHERE s.id = $1 AND {COPIED_ALONE} LIMIT 1"
        );
        let system: Option<String> = sqlx::query_scalar(fixed(sql)).bind(s.id).fetch_optional(&mut *tx).await?;
        if let Some(system) = system {
            return Err(Error::conflict(kept_in(Some(&system))));
        }
    }
    Ok(())
}

/// A session `s` that another system sent without a weekly pattern, and nobody said yet that Harbor runs such classes.
/// An export of this Harbor names its own sessions by their id, and those were always Harbor's.
const COPIED_ALONE: &str = "(s.pattern_id IS NULL AND platform.runner(s.club_id, 'classes', NULL, s.activity_id) IS DISTINCT FROM 'here'
     AND EXISTS (SELECT 1 FROM bookings.external_ref WHERE kind = 'session' AND record_id = s.id AND value <> s.id::text))";

/// A session `s` that another system still runs, so nothing here may change it or make it public.
pub fn kept_there() -> String {
    format!(
        "(platform.runner(s.club_id, 'classes', NULL, s.activity_id) IS NOT DISTINCT FROM 'there'
           OR EXISTS (SELECT 1 FROM bookings.pattern WHERE id = s.pattern_id AND NOT makes) OR {COPIED_ALONE})"
    )
}

pub fn kept_in(system: Option<&str>) -> String {
    format!("This class is still kept in {}. Change it there.", system.unwrap_or("another system"))
}

/// Classes and patterns still kept in another system are changed there. Their copies here only follow.
pub async fn may_write(tx: &mut PgConnection, by: &By, club: Uuid, activity: Uuid, pattern: Option<Uuid>) -> Result<()> {
    if by.quiet {
        return Ok(());
    }
    owner::may_write(tx, club, "classes", None, Some(activity)).await?;
    let kept: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT (SELECT system FROM bookings.external_ref WHERE kind = 'pattern' AND record_id = p.id LIMIT 1) FROM bookings.pattern p WHERE p.id = $1 AND NOT p.makes",
    )
    .bind(pattern)
    .fetch_optional(tx)
    .await?;
    match kept {
        Some((system,)) => Err(Error::conflict(kept_in(system.as_deref()))),
        None => Ok(()),
    }
}

/// Something that fills a space, or another that shares a part of its floor.
pub struct Fills {
    /// The space that was asked for.
    asked: String,
    /// What it was asked for.
    wants: Stay,
    it: BlockedBy,
    stay: Stay,
}

impl Fills {
    pub fn refusal(self, by: &By, site: &Site) -> Error {
        let (why, it) = self.words(by, site);
        taken(why, it)
    }

    /// What is in the way. Whoever may not read the schedule of the club hears only that the space is not free.
    pub fn words(self, by: &By, site: &Site) -> (String, Option<BlockedBy>) {
        let Self { asked, wants, it, stay } = self;
        if !by.reads(site.id) {
            return (format!("{asked} is not free then. Choose another time or room."), None);
        }
        let when = time::say(site.zone, stay.starts, stay.ends);
        let after = match (stay.setup, stay.turnover) {
            (0, 0) => String::new(),
            (0, after) => format!(", and is kept free for {after} minutes after"),
            (before, 0) => format!(", and is kept free for {before} minutes before"),
            (before, after) => format!(", and is kept free for {before} minutes before and {after} after"),
        };
        let mut why = if it.space == asked {
            format!("{asked} is taken by {}, {when}{after}.", it.name)
        } else {
            // A rental has a number for its name, and here that begins a sentence.
            let name = it.name.strip_prefix("rental ").map_or_else(|| it.name.clone(), |n| format!("Rental {n}"));
            format!("{asked} is not free. {name} is on {}, {when}{after}.", it.space)
        };
        // Said only when it would fit without them. Nobody could see what is wrong otherwise.
        if wants.ends <= stay.from() || wants.starts >= stay.to() {
            why += &format!(" With the minutes around it, this needs {asked} from {}.", time::say(site.zone, wants.from(), wants.to()));
        }
        (why, Some(it))
    }
}

/// Refuses a time that is not free, with the way to what fills it.
pub fn taken(why: String, blocked_by: Option<BlockedBy>) -> Error {
    Error::Told(Box::new(Problem { kind: "conflict".into(), status: StatusCode::CONFLICT.as_u16(), detail: why, field: None, blocked_by }))
}

/// What already fills a space then: something in it, in the whole it is part of, or in a part that overlaps it.
pub async fn space_taken(db: &mut PgConnection, site: &Site, space: Uuid, wants: Stay, except: Uuid) -> Result<Option<Fills>> {
    type Taken = (String, Uuid, String, Option<String>, bool, Uuid, DateTime<Utc>, DateTime<Utc>, i32, i32);
    let row: Option<Taken> = sqlx::query_as(
        "SELECT (SELECT name FROM bookings.space WHERE id = $1), sp.id, sp.name, coalesce(s.title, o.name, a.name,
             CASE WHEN r.id IS NOT NULL THEN 'rental ' || r.number WHEN h.kind = 'rental' THEN 'a rental' ELSE h.title END), s.id IS NOT NULL, u.source_id, coalesce(s.starts_at, h.starts_at),
           coalesce(s.ends_at, h.ends_at), coalesce(s.setup_minutes, h.setup_minutes), coalesce(s.turnover_minutes, h.turnover_minutes)
         FROM bookings.space_use u JOIN bookings.space sp ON sp.id = u.space_id
         LEFT JOIN bookings.session s ON s.id = u.source_id LEFT JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
         LEFT JOIN bookings.space_hold h ON h.id = u.source_id LEFT JOIN rentals.date d ON d.hold_id = h.id LEFT JOIN rentals.agreement r ON r.id = d.agreement_id
         WHERE u.live AND u.space_id = ANY (ARRAY(SELECT spaces.touching($1))) AND u.during && tstzrange($2, $3) AND u.source_id <> $4
         ORDER BY u.space_id <> $1, lower(u.during), u.source_id LIMIT 1",
    )
    .bind(space)
    .bind(wants.from())
    .bind(wants.to())
    .bind(except)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(asked, space_id, space, name, is_session, id, starts, ends, setup, turnover)| {
        let kind = if is_session { "session" } else { "hold" };
        let (starts_local, minutes) = (time::write(site.zone, starts), (ends - starts).num_minutes() as i32);
        let it = BlockedBy { kind: kind.into(), id, name: name.unwrap_or_default(), space_id, space, starts_local, minutes };
        Fills { asked, wants, it, stay: Stay { starts, ends, setup, turnover } }
    }))
}

/// Where an instructor already is then, in words. `teaching_only` leaves out the times they are away.
pub async fn instructor_busy(
    db: &mut PgConnection,
    site: &Site,
    who: Uuid,
    (from, to): (DateTime<Utc>, DateTime<Utc>),
    except: Uuid,
    teaching_only: bool,
) -> Result<Option<String>> {
    type Busy = (String, Option<String>, Option<String>, DateTime<Utc>, DateTime<Utc>);
    let row: Option<Busy> = sqlx::query_as(
        "SELECT i.name, coalesce(s.title, o.name, a.name), c.name, lower(u.during), upper(u.during)
         FROM bookings.instructor_use u JOIN bookings.instructor i ON i.id = u.instructor_id
         LEFT JOIN bookings.session_staff st ON st.id = u.source_id LEFT JOIN bookings.session s ON s.id = st.session_id
         LEFT JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN bookings.offering o ON o.id = s.offering_id LEFT JOIN platform.club c ON c.id = s.club_id
         WHERE u.live AND u.instructor_id = $1 AND u.during && tstzrange($2, $3) AND s.id IS DISTINCT FROM $4 AND (u.teaches OR NOT $5) ORDER BY lower(u.during) LIMIT 1",
    )
    .bind(who)
    .bind(from)
    .bind(to)
    .bind(except)
    .bind(teaching_only)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(name, what, club, a, b)| {
        let when = time::say(site.zone, a, b);
        match (what, club) {
            (Some(what), Some(club)) if club == site.name => format!("{name} is teaching {what}, {when}."),
            (Some(what), Some(club)) => format!("{name} is teaching {what} at {club}, {when}."),
            _ => format!("{name} is away, {when}."),
        }
    }))
}

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug, PartialEq)]
pub struct Assign {
    pub instructor_id: Uuid,
    /// `lead`, `assistant` or `cover`. Lead when it is left out.
    pub role: Option<String>,
    /// Needed when their qualification is missing or has run out.
    pub reason: Option<String>,
}

impl Assign {
    fn role(&self) -> &str {
        self.role.as_deref().unwrap_or("lead")
    }
}

/// Everything a new session is made from.
#[derive(Clone)]
pub struct Make {
    pub activity_id: Uuid,
    pub space_id: Option<Uuid>,
    pub starts_at: DateTime<Utc>,
    pub minutes: Option<i32>,
    pub capacity: Option<i32>,
    pub waitlist_size: Option<i32>,
    pub setup_minutes: Option<i32>,
    pub turnover_minutes: Option<i32>,
    pub staff: Vec<Assign>,
    pub pattern: Option<(Uuid, NaiveDate)>,
    pub offering_id: Option<Uuid>,
    pub part_id: Option<Uuid>,
    pub title: Option<String>,
    pub note: Option<String>,
    pub teams: Option<(Uuid, Uuid)>,
    pub publish: bool,
}

impl Make {
    pub fn new(activity_id: Uuid, starts_at: DateTime<Utc>) -> Self {
        Self {
            activity_id,
            space_id: None,
            starts_at,
            minutes: None,
            capacity: None,
            waitlist_size: None,
            setup_minutes: None,
            turnover_minutes: None,
            staff: Vec::new(),
            pattern: None,
            offering_id: None,
            part_id: None,
            title: None,
            note: None,
            teams: None,
            publish: false,
        }
    }
}

async fn space_here(db: &mut PgConnection, site: &Site, space: Uuid) -> Result<()> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT name, state FROM bookings.space WHERE id = $1 AND club_id = $2").bind(space).bind(site.id).fetch_optional(db).await?;
    match row {
        None => Err(Error::invalid("space_id", format!("There is no such space at {}.", site.name))),
        Some((name, state)) if state == "closed" => Err(Error::invalid("space_id", format!("{name} is closed."))),
        Some(_) => Ok(()),
    }
}

/// Refuses an instructor who is elsewhere, or who lacks what the activity needs and has no reason given.
/// `stays_on` is for somebody whose class it is: they keep it while they are away, until somebody else takes it.
async fn may_teach(
    db: &mut PgConnection,
    by: &By,
    site: &Site,
    a: &Assign,
    (class, activity): (Uuid, Uuid),
    (from, to): (DateTime<Utc>, DateTime<Utc>),
    stays_on: bool,
) -> Result<()> {
    if !["lead", "assistant", "cover"].contains(&a.role()) {
        return Err(Error::invalid("staff", "A role is lead, assistant or cover."));
    }
    if let Some(why) = instructor_busy(db, site, a.instructor_id, (from, to), class, stays_on || by.quiet).await? {
        return Err(Error::conflict(why));
    }
    if by.quiet {
        return Ok(());
    }
    let date = time::local(site.zone, from).date();
    if let Some(why) = instructors::not_qualified(db, a.instructor_id, activity, site.id, date).await?
        && optional(&a.reason).is_none()
    {
        return Err(Error::invalid("reason", format!("{why} Give a reason to put them on it anyway.")));
    }
    Ok(())
}

async fn put_on(tx: &mut PgConnection, session: Uuid, activity: Uuid, date: NaiveDate, a: &Assign) -> Result<()> {
    sqlx::query(
        "INSERT INTO bookings.session_staff (id, session_id, instructor_id, role, reason, pay_basis, pay_minor, pay_currency)
         SELECT $1, $2, $3, $4, $5, r.basis, r.amount_minor, r.currency FROM (SELECT 1) one
         LEFT JOIN LATERAL (SELECT basis, amount_minor, currency FROM bookings.pay_rate
           WHERE instructor_id = $3 AND (activity_id IS NULL OR activity_id = $6) AND starts_on <= $7
           ORDER BY activity_id IS NULL, starts_on DESC LIMIT 1) r ON true",
    )
    .bind(Uuid::now_v7())
    .bind(session)
    .bind(a.instructor_id)
    .bind(a.role())
    .bind(optional(&a.reason))
    .bind(activity)
    .bind(date)
    .execute(tx)
    .await
    .said()?;
    Ok(())
}

/// Makes one session, once nothing is in its way. The caller holds the club's schedule.
pub async fn make(tx: &mut PgConnection, actor: &By, site: &Site, m: &Make) -> Result<Uuid> {
    type Usual = (bool, String, i32, i32, i32);
    let usual: Option<Usual> =
        sqlx::query_as("SELECT offered, name, minutes, capacity, waitlist_size FROM bookings.activity_at WHERE id = $1 AND club_id = $2")
            .bind(m.activity_id)
            .bind(site.id)
            .fetch_optional(&mut *tx)
            .await?;
    may_write(tx, actor, site.id, m.activity_id, m.pattern.map(|p| p.0)).await?;
    let (offered, name, minutes, mut capacity, mut waitlist) = usual.ok_or_else(|| Error::invalid("activity_id", "There is no such activity."))?;
    if !offered && !actor.quiet {
        return Err(Error::invalid("activity_id", format!("{name} is not offered at {}.", site.name)));
    }
    let minutes = m.minutes.unwrap_or(minutes);
    within("minutes", minutes, 5, 1440)?;
    if let Some(offering) = m.offering_id {
        // The places belong to the program: everyone enrolled must fit into every session.
        capacity = programs::places(tx, offering, m.part_id, m.activity_id).await?;
        waitlist = 0;
    } else {
        capacity = m.capacity.unwrap_or(capacity);
        waitlist = m.waitlist_size.unwrap_or(waitlist);
    }
    within("capacity", capacity, 1, 10_000)?;
    within("waitlist_size", waitlist, 0, 10_000)?;
    minutes::allowed(m.setup_minutes, m.turnover_minutes)?;
    // What another system sends stands as close together there as it likes.
    let usual = minutes::usual(tx, site.id, m.activity_id, m.space_id.filter(|_| !actor.quiet)).await?;
    let (setup, turnover) = (m.setup_minutes.unwrap_or(usual.setup), m.turnover_minutes.unwrap_or(usual.turnover));
    let ends = m.starts_at + Duration::minutes(minutes.into());
    let date = time::local(site.zone, m.starts_at).date();
    let id = Uuid::now_v7();
    if let Some(space) = m.space_id {
        space_here(tx, site, space).await?;
        if let Some(why) = space_taken(tx, site, space, Stay { starts: m.starts_at, ends, setup, turnover }, id).await? {
            return Err(why.refusal(actor, site));
        }
    }
    for a in &m.staff {
        may_teach(tx, actor, site, a, (id, m.activity_id), (m.starts_at, ends), m.pattern.is_some()).await?;
    }
    sqlx::query(
        "INSERT INTO bookings.session (id, activity_id, club_id, space_id, pattern_id, pattern_date, offering_id, part_id, title, starts_at, ends_at, on_date,
           turnover_minutes, capacity, waitlist_size, state, published_at, note, home_team_id, away_team_id, setup_minutes)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, CASE WHEN $16 = 'published' THEN now() END, $17, $18, $19, $20)",
    )
    .bind(id)
    .bind(m.activity_id)
    .bind(site.id)
    .bind(m.space_id)
    .bind(m.pattern.map(|p| p.0))
    .bind(m.pattern.map(|p| p.1))
    .bind(m.offering_id)
    .bind(m.part_id)
    .bind(&m.title)
    .bind(m.starts_at)
    .bind(ends)
    .bind(date)
    .bind(turnover)
    .bind(capacity)
    .bind(waitlist)
    .bind(if m.publish { "published" } else { "planned" })
    .bind(&m.note)
    .bind(m.teams.map(|t| t.0))
    .bind(m.teams.map(|t| t.1))
    .bind(setup)
    .execute(&mut *tx)
    .await
    .said()?;
    for a in &m.staff {
        put_on(tx, id, m.activity_id, date, a).await?;
    }
    if m.offering_id.is_some() {
        programs::seat_in_session(tx, id).await?;
    }
    if m.publish {
        event(tx, actor, "session.published", ("session", id), 1, json!({ "club_id": site.id })).await?;
    }
    Ok(id)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewSession {
    pub activity_id: Uuid,
    pub club_id: Uuid,
    pub space_id: Option<Uuid>,
    /// The start on the club's clock, such as `2030-01-31T18:00`.
    pub starts_local: String,
    /// The activity's own length and places when these are left out.
    pub minutes: Option<i32>,
    pub capacity: Option<i32>,
    pub waitlist_size: Option<i32>,
    /// Minutes to keep the room free before it. What the room asks for when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<i32>,
    /// Minutes to keep the room free after it. When it is left out, what the room or the activity asks for, whichever is longer.
    pub turnover_minutes: Option<i32>,
    #[serde(default)]
    pub staff: Vec<Assign>,
    pub offering_id: Option<Uuid>,
    pub part_id: Option<Uuid>,
    pub title: Option<String>,
    pub note: Option<String>,
    /// Let people see it at once. Planned when it is left out.
    #[serde(default)]
    pub publish: bool,
}

/// Add a session to the schedule.
#[utoipa::path(post, path = "/v1/schedule/sessions", operation_id = "addSession", tag = "Schedule", request_body = NewSession,
    responses((status = 201, body = Session), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewSession>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    caller.need_at("schedule.write", body.club_id)?;
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/schedule/sessions");
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    lock_schedule(tx, body.club_id).await?;
    let site = site(tx, body.club_id).await?;
    lock_instructors(tx, &body.staff.iter().map(|a| a.instructor_id).collect::<Vec<_>>()).await?;
    let id = make(
        tx,
        &actor,
        &site,
        &Make {
            space_id: body.space_id,
            minutes: body.minutes,
            capacity: body.capacity,
            waitlist_size: body.waitlist_size,
            setup_minutes: body.setup_minutes,
            turnover_minutes: body.turnover_minutes,
            staff: body.staff.clone(),
            offering_id: body.offering_id,
            part_id: body.part_id,
            title: optional(&body.title),
            note: optional(&body.note),
            publish: body.publish,
            ..Make::new(body.activity_id, time::moment(site.zone, time::read("starts_local", &body.starts_local)?))
        },
    )
    .await?;
    let made = one(tx, id).await?;
    audit(tx, &actor, "session.added", ("session", id), None, None, Some(json!({ "name": made.name, "starts_local": made.starts_local, "space": made.space })))
        .await?;
    event(tx, &actor, "session.created", ("session", id), made.version, json!({ "club_id": site.id })).await?;
    let answer = Answer::new(StatusCode::CREATED, made.version, &made)?;
    change.finish(&app, answer).await
}

/// Only the fields you send are changed. Send an empty text to clear one.
#[derive(Serialize, Deserialize, ToSchema, Default, Clone)]
pub struct SessionChange {
    pub starts_local: Option<String>,
    pub minutes: Option<i32>,
    pub space_id: Option<String>,
    pub capacity: Option<i32>,
    pub waitlist_size: Option<i32>,
    /// Minutes to keep the room free before it. In another room it takes what that room asks for when this is left out, unless it had minutes of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<i32>,
    /// The same after it.
    pub turnover_minutes: Option<i32>,
    pub title: Option<String>,
    pub note: Option<String>,
    /// Everyone who teaches it from now on.
    pub staff: Option<Vec<Assign>>,
    /// Whether everyone booked is told of a new time, room or instructor. They are when it is left out.
    pub tell_members: Option<bool>,
    /// Tell the coaches: who is new on it, who it is taken from, and who teaches it at a new time or in a new room. Nobody is told when it is left out.
    pub tell_coaches: Option<bool>,
    /// When you change several sessions one after another: what holds them together, so that each coach gets one message about all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<SettleSet>,
    /// The set this change belongs to, once it is begun.
    #[serde(skip)]
    pub part_of: Option<Uuid>,
}

/// The club and instructors a change to this session touches, locked in the agreed order.
async fn lock_for(tx: &mut PgConnection, id: Uuid, staff: Option<&[Assign]>) -> Result<Site> {
    let (club,): (Uuid,) = sqlx::query_as("SELECT club_id FROM bookings.session WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::not_found("session"))?;
    lock_schedule(tx, club).await?;
    let on: Vec<(Uuid,)> =
        sqlx::query_as("SELECT instructor_id FROM bookings.session_staff WHERE session_id = $1 AND removed_at IS NULL").bind(id).fetch_all(&mut *tx).await?;
    let ids: Vec<Uuid> = on.into_iter().map(|r| r.0).chain(staff.into_iter().flatten().map(|a| a.instructor_id)).collect();
    lock_instructors(tx, &ids).await?;
    site(tx, club).await
}

/// Changes one session and tells everyone booked when its time, room or instructor is different.
/// The caller holds the club's schedule. `by_hand` keeps it out of later changes to its pattern.
pub async fn alter(tx: &mut PgConnection, actor: &By, site: &Site, before: &Session, c: &SessionChange, by_hand: bool) -> Result<Session> {
    if before.state == "cancelled" {
        return Err(Error::conflict("This session was cancelled. Add a new one instead."));
    }
    let id = before.id;
    let starts = match &c.starts_local {
        Some(text) => time::moment(site.zone, time::read("starts_local", text)?),
        None => before.starts_at,
    };
    let minutes = c.minutes.unwrap_or(before.minutes);
    within("minutes", minutes, 5, 1440)?;
    let ends = starts + Duration::minutes(minutes.into());
    let space = changed_id("space_id", &c.space_id, before.space_id)?;
    let new_room = space != before.space_id;
    minutes::allowed(c.setup_minutes, c.turnover_minutes)?;
    let mut around = (before.setup_minutes, before.turnover_minutes);
    if new_room && !actor.quiet {
        let here = minutes::usual(tx, site.id, before.activity_id, before.space_id).await?;
        let there = minutes::usual(tx, site.id, before.activity_id, space).await?;
        around = here.taken_to(&there, around);
    }
    let (setup, turnover) = (c.setup_minutes.unwrap_or(around.0), c.turnover_minutes.unwrap_or(around.1));
    let capacity = c.capacity.unwrap_or(before.capacity);
    if before.offering_id.is_some() && capacity != before.capacity {
        return Err(Error::invalid("capacity", "The places belong to the program. Change them there."));
    }
    within("capacity", capacity, 1, 10_000)?;
    if capacity < before.taken {
        return Err(Error::invalid("capacity", format!("{} people are booked. Cancel some of them first.", before.taken)));
    }
    let waitlist = c.waitlist_size.unwrap_or(before.waitlist_size);
    if waitlist < before.waiting {
        return Err(Error::invalid("waitlist_size", format!("{} people are waiting.", before.waiting)));
    }
    let moved = starts != before.starts_at || ends != before.ends_at;
    if let Some(space) = space
        && (moved || new_room || setup > before.setup_minutes || turnover > before.turnover_minutes)
    {
        if new_room {
            space_here(tx, site, space).await?;
        }
        if let Some(why) = space_taken(tx, site, space, Stay { starts, ends, setup, turnover }, id).await? {
            return Err(why.refusal(actor, site));
        }
    }
    let kept: Vec<Assign> =
        before.staff.iter().map(|t| Assign { instructor_id: t.instructor_id, role: Some(t.role.clone()), reason: t.reason.clone() }).collect();
    let mut staff = c.staff.clone().unwrap_or_else(|| kept.clone());
    for a in &mut staff {
        // Someone who was already let on with a reason stays on with it.
        if optional(&a.reason).is_none() {
            a.reason = kept.iter().find(|k| k.instructor_id == a.instructor_id).and_then(|k| k.reason.clone());
        }
        a.role.get_or_insert_with(|| "lead".into());
    }
    let once_on: Vec<Uuid> = sqlx::query_scalar("SELECT instructor_id FROM bookings.session_staff WHERE session_id = $1 AND removed_at IS NOT NULL")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    for a in &staff {
        if moved || !kept.contains(a) {
            let stays_on = match before.staff.iter().find(|t| t.instructor_id == a.instructor_id) {
                Some(t) => t.away || !moved,
                None => once_on.contains(&a.instructor_id),
            };
            may_teach(tx, actor, site, a, (id, before.activity_id), (starts, ends), stays_on).await?;
        }
    }
    // People taken off go first, so that swapping two of them never meets itself.
    for k in kept.iter().filter(|k| !staff.contains(k)) {
        remove_staff(tx, id, k.instructor_id).await?;
    }
    let date = time::local(site.zone, starts).date();
    sqlx::query(
        "UPDATE bookings.session SET starts_at = $2, ends_at = $3, on_date = $4, space_id = $5, turnover_minutes = $6, capacity = $7, waitlist_size = $8,
           title = $9, note = $10, by_hand = by_hand OR $11, setup_minutes = $12, version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(starts)
    .bind(ends)
    .bind(date)
    .bind(space)
    .bind(turnover)
    .bind(capacity)
    .bind(waitlist)
    .bind(changed(&c.title, &before.title))
    .bind(changed(&c.note, &before.note))
    .bind(by_hand)
    .bind(setup)
    .execute(&mut *tx)
    .await
    .said()?;
    for a in staff.iter().filter(|a| !kept.contains(a)) {
        put_on(tx, id, before.activity_id, date, a).await?;
    }
    if staff.iter().any(|a| a.role() != "assistant") {
        sqlx::query("UPDATE bookings.cover_request SET state = 'withdrawn' WHERE session_id = $1 AND staff_id IS NULL AND state = 'open'")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    if c.staff.is_some() {
        // A request that was taken goes with whoever teaches now. Nothing is covered when nobody does, or who asked for it.
        sqlx::query(
            "UPDATE bookings.cover_request r SET state = CASE WHEN t.who IS NULL THEN 'withdrawn' ELSE 'taken' END, taken_by_id = t.who
             FROM (SELECT x.id, CASE WHEN st.instructor_id IS DISTINCT FROM $2 THEN $2 END AS who FROM bookings.cover_request x
               LEFT JOIN bookings.session_staff st ON st.id = x.staff_id WHERE x.session_id = $1 AND x.state = 'taken' AND x.taken_by_id <> ALL($3)) t
             WHERE r.id = t.id",
        )
        .bind(id)
        .bind(staff.iter().find(|a| a.role() != "assistant").map(|a| a.instructor_id))
        .bind(staff.iter().map(|a| a.instructor_id).collect::<Vec<_>>())
        .execute(&mut *tx)
        .await?;
    }
    if new_room {
        bookings::reseat(tx, id).await?;
    }
    // Where another system says when a class is, it also says so again after the rules of a time zone changed. Its hour is the same.
    let same_hour = moved && !by_hand && zones::only_the_clock(tx, id, before.starts_at, starts).await? && minutes == before.minutes;
    if starts != before.starts_at && !same_hour {
        bookings::moved(tx, id, before.starts_at, starts).await?;
    }
    let after = one(tx, id).await?;
    let taught_by = |s: &Session| {
        let mut ids: Vec<Uuid> = s.staff.iter().map(|t| t.instructor_id).collect();
        ids.sort();
        ids
    };
    let mut what = Vec::new();
    if moved {
        what.push("time");
    }
    if new_room {
        what.push("room");
    }
    if taught_by(before) != taught_by(&after) {
        what.push("instructor");
    }
    let tells = c.tell_coaches == Some(true) && after.starts_at > Utc::now();
    let stays: Vec<Uuid> = kept.iter().map(|k| k.instructor_id).filter(|w| staff.iter().any(|a| a.instructor_id == *w)).collect();
    let was = if tells && (moved || new_room) { Some(was_at(tx, before).await?) } else { None };
    if !what.is_empty() {
        let mut data = json!({ "club_id": site.id, "changed": what });
        if let Some(was) = was.as_ref().filter(|_| !stays.is_empty()) {
            data["tells"] = json!(stays);
            data["was"] = was.clone();
            if let Some(set) = c.part_of {
                data["part_of"] = json!(set);
            }
        }
        event(tx, actor, "session.changed", ("session", id), after.version, data).await?;
        if before.state == "published" && before.starts_at > Utc::now() && c.tell_members.unwrap_or(true) {
            tell_members(tx, actor, before, &after, what).await?;
        }
    }
    if tells {
        let had: Vec<Uuid> = kept.iter().map(|k| k.instructor_id).collect();
        let instead: Vec<Uuid> = had.iter().filter(|w| !staff.iter().any(|a| a.instructor_id == **w)).copied().collect();
        let new: Vec<&Assign> = staff.iter().filter(|a| !had.contains(&a.instructor_id)).collect();
        say_who_teaches(tx, actor, &after, new, &instead, was, c.part_of).await?;
    }
    if capacity > before.capacity {
        bookings::promote(tx, actor, id).await?;
        return one(tx, id).await;
    }
    Ok(after)
}

/// Tells everyone booked or waiting. Members know a class by who leads it, so a change of assistants is no news to them.
async fn tell_members(tx: &mut PgConnection, actor: &By, before: &Session, after: &Session, mut changed: Vec<&str>) -> Result<()> {
    let leads = |s: &Session| s.staff.iter().filter(|t| t.role != "assistant").map(|t| t.instructor_id).collect::<BTreeSet<_>>();
    let now = leads(after);
    changed.retain(|w| *w != "instructor");
    if leads(before) != now {
        changed.push("instructor");
    }
    if changed.is_empty() {
        return Ok(());
    }
    let mut data = json!({ "changed": changed, "has_coach": !now.is_empty() });
    if before.starts_at != after.starts_at {
        data["was"]["starts_at"] = json!(before.starts_at);
    }
    if before.space_id != after.space_id {
        data["was"]["space_id"] = json!(before.space_id);
    }
    bookings::tell(tx, actor, after.id, "booking.session_changed", data).await
}

/// Where a class stood before a change, for telling its coaches. One that is changed twice in a row stood where they last heard of it.
async fn was_at(tx: &mut PgConnection, s: &Session) -> Result<Value> {
    let waits: Option<Value> = sqlx::query_scalar(
        "SELECT data -> 'was' FROM platform.outbox_event WHERE routed_at IS NULL AND type = 'session.changed' AND subject_id = $1 AND data ? 'tells' ORDER BY id DESC LIMIT 1",
    )
    .bind(s.id)
    .fetch_optional(tx)
    .await?;
    Ok(waits.unwrap_or_else(|| json!({ "starts_at": s.starts_at, "ends_at": s.ends_at, "space_id": s.space_id })))
}

/// Writes down who is new on a class and who is off it, for telling them.
pub(super) async fn say_who_teaches(
    tx: &mut PgConnection,
    actor: &By,
    s: &Session,
    mut new: Vec<&Assign>,
    instead: &[Uuid],
    was: Option<Value>,
    part_of: Option<Uuid>,
) -> Result<()> {
    let about = |instead: &[Uuid]| {
        let mut data = json!({ "club_id": s.club_id, "session_id": s.id, "instead_of": instead });
        if let Some(was) = &was {
            data["was"] = was.clone();
        }
        if let Some(set) = part_of {
            data["part_of"] = json!(set);
        }
        data
    };
    // Whoever leads comes first, and is named to those it is taken from. The others say nothing of them, so they hear it once.
    new.sort_by_key(|a| a.role() == "assistant");
    for (n, a) in new.iter().enumerate() {
        let mut data = about(if n == 0 { instead } else { &[] });
        data["instructor_id"] = json!(a.instructor_id);
        event(tx, actor, "session.covered", ("session", s.id), s.version, data).await?;
    }
    if new.is_empty() && !instead.is_empty() {
        event(tx, actor, "session.covered", ("session", s.id), s.version, about(instead)).await?;
    }
    Ok(())
}

pub async fn remove_staff(tx: &mut PgConnection, session: Uuid, instructor: Uuid) -> Result<()> {
    sqlx::query(
        "WITH off AS (UPDATE bookings.session_staff SET removed_at = now() WHERE session_id = $1 AND instructor_id = $2 AND removed_at IS NULL RETURNING id)
         UPDATE bookings.cover_request SET state = 'withdrawn' WHERE state = 'open' AND staff_id IN (SELECT id FROM off)",
    )
    .bind(session)
    .bind(instructor)
    .execute(tx)
    .await?;
    Ok(())
}

/// Change a session. Needs `If-Match` with the version you read. Everyone booked is told when the time, room or instructor changes.
#[utoipa::path(patch, path = "/v1/schedule/sessions/{id}", operation_id = "changeSession", tag = "Schedule",
    params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = SessionChange,
    responses((status = 200, body = Session), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SessionChange>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(mut body) = body?;
    let expected = change::expected_version(&headers)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PATCH /v1/schedule/sessions/{id} {expected}"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let site = lock_for(tx, id, body.staff.as_deref()).await?;
    caller.need_of("schedule.write", site.id, "session")?;
    let before = held(tx, &actor, id).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    if let Some(set) = &body.set {
        body.part_of = Some(uncovered::begin_set(tx, &caller, set.id).await?);
    }
    let after = alter(tx, &actor, &site, &before, &body, true).await?;
    if let (Some(set), Some(part_of)) = (&body.set, body.part_of) {
        uncovered::add_to_set(tx, part_of, 1, set.more).await?;
    }
    let (old, new) = differences(&before, &after)?;
    audit(tx, &actor, "session.changed", ("session", id), None, Some(old), Some(new)).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Cancelling {
    /// Told to everyone booked.
    pub reason: String,
    /// Tell whoever teaches it. The reason is not in that message. Nobody is told when it is left out.
    pub tell_coaches: Option<bool>,
    /// When you cancel several sessions one after another: what holds them together, so that each coach gets one message about all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<SettleSet>,
}

/// That whoever teaches a class hears of it, and the set it belongs to.
#[derive(Clone, Copy)]
pub struct Heard {
    pub part_of: Option<Uuid>,
}

/// Cancels one session: everyone is told, sessions go back to their packs and the waitlist is cleared.
pub async fn call_off(tx: &mut PgConnection, actor: &By, s: &Session, reason: &str, coaches: Option<Heard>) -> Result<()> {
    if s.state == "cancelled" {
        return Err(Error::conflict("This session was already cancelled."));
    }
    if s.ends_at <= Utc::now() && !actor.quiet {
        return Err(Error::conflict("This session has already taken place."));
    }
    let told = bookings::release(tx, actor, s.id).await?;
    sqlx::query("UPDATE bookings.cover_request SET state = 'withdrawn' WHERE session_id = $1 AND state = 'open'").bind(s.id).execute(&mut *tx).await?;
    sqlx::query("UPDATE bookings.session SET state = 'cancelled', cancel_reason = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(s.id)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
    let mut data = json!({ "club_id": s.club_id, "bookings": told });
    let mut by = By { quiet: actor.quiet, tells: actor.tells, ..By::from((**actor).clone()) };
    if let Some(heard) = coaches.filter(|_| s.starts_at > Utc::now() && !s.staff.is_empty()) {
        data["tells"] = json!(s.staff.iter().map(|t| t.instructor_id).collect::<Vec<_>>());
        if let Some(set) = heard.part_of {
            data["part_of"] = json!(set);
        }
        // Coaches can hear of it when members do not.
        by.tells = true;
    }
    event(tx, &by, "session.cancelled", ("session", s.id), s.version + 1, data).await
}

/// Cancel a session. It needs a reason.
#[utoipa::path(post, path = "/v1/schedule/sessions/{id}/cancel", operation_id = "cancelSession", tag = "Schedule", params(("id" = Uuid, Path)), request_body = Cancelling,
    responses((status = 200, body = Session), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn cancel(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Cancelling>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let reason = filled("reason", &body.reason)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/schedule/sessions/{id}/cancel"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let site = lock_for(tx, id, None).await?;
    caller.need_of("schedule.write", site.id, "session")?;
    let before = held(tx, &actor, id).await?;
    let part_of = match &body.set {
        Some(set) => Some(uncovered::begin_set(tx, &caller, set.id).await?),
        None => None,
    };
    call_off(tx, &actor, &before, &reason, (body.tell_coaches == Some(true)).then_some(Heard { part_of })).await?;
    if let (Some(set), Some(part_of)) = (&body.set, part_of) {
        uncovered::add_to_set(tx, part_of, 1, set.more).await?;
    }
    let after = one(tx, id).await?;
    let about = json!({ "name": before.name, "starts_local": before.starts_local, "reason": reason, "booked": before.taken, "waiting": before.waiting });
    audit(tx, &actor, "session.cancelled", ("session", id), None, None, Some(about)).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Span {
    pub club_id: Uuid,
    /// The first and last day, on the club's calendar.
    pub from: NaiveDate,
    pub to: NaiveDate,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Hold {
    pub id: Uuid,
    pub space_id: Uuid,
    pub space: String,
    /// `upkeep`, `rental`, `own_use`, or a kind the club added.
    pub kind: String,
    pub kind_name: String,
    /// `Reserved` where it is kept for a rental, unless a person who signed in asks.
    pub title: String,
    pub starts_local: String,
    pub minutes: i32,
    /// Minutes the room is kept free before it, and after it.
    pub setup_minutes: i32,
    pub turnover_minutes: i32,
    /// The rental it is kept for, who rents, and until when it is held if nobody confirmed it yet. Only for a person who signed in.
    pub rental_id: Option<Uuid>,
    pub renter: Option<String>,
    pub held_until_local: Option<String>,
}

/// Time an instructor cannot be given: away, or teaching at another club.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Busy {
    pub instructor_id: Uuid,
    pub starts_local: String,
    pub minutes: i32,
    /// Where they are. Empty when they are away.
    pub club: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Timetable {
    pub club_id: Uuid,
    pub time_zone: String,
    /// What the club's clock shows now.
    pub now_local: String,
    pub sessions: Vec<Session>,
    pub holds: Vec<Hold>,
    pub busy: Vec<Busy>,
    /// Sessions in this span that begin later than now and have nobody to teach them.
    pub uncovered: i64,
    /// Sessions still planned from now on, in this span and after it.
    pub planned: i64,
    pub open_covers: i64,
    pub open_rentals: i64,
    /// Classes in this span that show another hour than they were planned for, because the rules of the time zone changed.
    /// Harbor is moving them back to it.
    pub clocks_waiting: i64,
}

/// A club's timetable for a span of days, 45 at most.
#[utoipa::path(get, path = "/v1/schedule", operation_id = "readSchedule", tag = "Schedule", params(Span), responses((status = 200, body = Timetable), (status = 422, body = Problem)))]
pub async fn timetable(State(app): State<App>, caller: Caller, Query(q): Query<Span>) -> Result<Json<Timetable>> {
    caller.need_at("schedule.read", q.club_id)?;
    if q.to < q.from || (q.to - q.from).num_days() > 45 {
        return Err(Error::invalid("to", "Ask for 1 to 45 days at a time."));
    }
    let mut db = app.pool.acquire().await?;
    let site = site(&mut db, q.club_id).await?;
    let (from, to) = time::span(site.zone, q.from, q.to);
    let sessions: Vec<Session> = sqlx::query_as(fixed(format!("{SESSION} WHERE s.club_id = $1 AND s.on_date BETWEEN $2 AND $3 ORDER BY s.starts_at, s.id")))
        .bind(q.club_id)
        .bind(q.from)
        .bind(q.to)
        .fetch_all(&mut *db)
        .await?;
    let holds = sqlx::query_as(
        "SELECT h.id, h.space_id, sp.name AS space, h.kind, k.name AS kind_name, CASE WHEN h.kind = 'rental' AND NOT $4 THEN $5 ELSE coalesce(a.title, h.title) END AS title,
           a.id AS rental_id, coalesce(co.name, p.first_name || ' ' || p.last_name) AS renter,
           to_char(platform.local(a.held_until, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS held_until_local,
           to_char(platform.local(h.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local,
           (extract(epoch FROM h.ends_at - h.starts_at) / 60)::int AS minutes, h.setup_minutes, h.turnover_minutes
         FROM bookings.space_hold h JOIN bookings.space sp ON sp.id = h.space_id JOIN bookings.hold_kind k ON k.code = h.kind JOIN platform.club c ON c.id = sp.club_id
         LEFT JOIN rentals.date d ON d.hold_id = h.id AND $4 LEFT JOIN rentals.agreement a ON a.id = d.agreement_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id
         WHERE sp.club_id = $1 AND h.removed_at IS NULL AND h.starts_at < $3 AND h.ends_at > $2 ORDER BY h.starts_at, h.id",
    )
    .bind(q.club_id)
    .bind(from)
    .bind(to)
    .bind(caller.person().is_ok())
    .bind(super::rentals::RESERVED)
    .fetch_all(&mut *db)
    .await?;
    let busy = sqlx::query_as(
        "SELECT u.instructor_id, to_char(platform.local(lower(u.during), here.zone_moments, here.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local,
           (extract(epoch FROM upper(u.during) - lower(u.during)) / 60)::int AS minutes, c.name AS club
         FROM bookings.instructor_use u JOIN platform.club here ON here.id = $1 LEFT JOIN bookings.session_staff st ON st.id = u.source_id LEFT JOIN bookings.session s ON s.id = st.session_id
         LEFT JOIN platform.club c ON c.id = s.club_id
         WHERE u.live AND u.during && tstzrange($2, $3) AND s.club_id IS DISTINCT FROM $1
           AND EXISTS (SELECT 1 FROM bookings.instructor_club WHERE instructor_id = u.instructor_id AND club_id = $1 AND live) ORDER BY lower(u.during)",
    )
    .bind(q.club_id)
    .bind(from)
    .bind(to)
    .fetch_all(&mut *db)
    .await?;
    let (planned, open_covers, open_rentals) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM bookings.session WHERE club_id = $1 AND state = 'planned' AND starts_at > now()),
           (SELECT count(*) FROM bookings.cover_request r JOIN bookings.session s ON s.id = r.session_id WHERE s.club_id = $1 AND r.state = 'open' AND s.starts_at > now()),
           (SELECT count(*) FROM bookings.rental_request r JOIN bookings.space sp ON sp.id = r.space_id WHERE sp.club_id = $1 AND r.state = 'asked')",
    )
    .bind(q.club_id)
    .fetch_one(&mut *db)
    .await?;
    let clocks_waiting = sqlx::query_scalar(
        "SELECT count(*) FROM platform.clock_mended WHERE club_id = $1 AND state = 'due' AND kind = 'session' AND NOT copied AND was_at >= $2 AND was_at < $3",
    )
    .bind(q.club_id)
    .bind(from)
    .bind(to)
    .fetch_one(&mut *db)
    .await?;
    let now = Utc::now();
    let uncovered = sessions.iter().filter(|s| s.uncovered && s.starts_at > now).count() as i64;
    Ok(Json(Timetable {
        club_id: site.id,
        time_zone: site.zone.name().into(),
        now_local: time::write(site.zone, now),
        sessions,
        holds,
        busy,
        uncovered,
        planned,
        open_covers,
        clocks_waiting,
        open_rentals,
    }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Spot {
    pub id: Uuid,
    pub label: String,
    pub row_no: i32,
    pub col_no: i32,
    pub open: bool,
}

/// One session with everyone in it.
#[derive(Serialize, ToSchema)]
pub struct SessionDetail {
    #[serde(flatten)]
    pub session: Session,
    pub club: String,
    pub picks_spot: bool,
    pub roster: Vec<bookings::Place>,
    pub waitlist: Vec<bookings::Place>,
    /// Another system keeps the waitlist and gives out the places that come free.
    pub line_there: bool,
    pub spots: Vec<Spot>,
    /// When cancelling begins to cost, and when the waitlist stops moving by itself.
    pub free_until: DateTime<Utc>,
    pub waitlist_until: DateTime<Utc>,
}

/// A session with its roster and waitlist.
#[utoipa::path(get, path = "/v1/schedule/sessions/{id}", operation_id = "readScheduledSession", tag = "Schedule", params(("id" = Uuid, Path)),
    responses((status = 200, body = SessionDetail), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need_any(&["schedule.read", "schedule.own"])?;
    let mut db = app.pool.acquire().await?;
    let session = one(&mut db, id).await?;
    super::need_session(&mut db, &caller, "schedule.read", session.club_id, id).await?;
    let terms = super::rules::terms(&mut db, session.activity_id, session.club_id).await?;
    let (picks_spot, club, line_there): (bool, String, bool) =
        sqlx::query_as("SELECT a.picks_spot, c.name, coalesce(platform.runner(c.id, 'classes', NULL, a.id) = 'there', false) FROM bookings.activity a, platform.club c WHERE a.id = $1 AND c.id = $2")
            .bind(session.activity_id)
            .bind(session.club_id)
            .fetch_one(&mut *db)
            .await?;
    let (roster, waitlist) = bookings::places(&mut db, &session).await?;
    let spots = match session.space_id.filter(|_| picks_spot) {
        Some(space) => {
            sqlx::query_as("SELECT id, label, row_no, col_no, open FROM bookings.spot WHERE space_id = $1 ORDER BY row_no, col_no, label")
                .bind(space)
                .fetch_all(&mut *db)
                .await?
        }
        None => Vec::new(),
    };
    let version = session.version;
    let detail = SessionDetail {
        free_until: terms.free_until(session.starts_at),
        waitlist_until: terms.waitlist_until(session.starts_at),
        session,
        club,
        picks_spot,
        roster,
        waitlist,
        line_there,
        spots,
    };
    Ok(([(header::ETAG, change::etag(version)?)], Json(detail)).into_response())
}
