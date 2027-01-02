//! Classes that need somebody else because a coach is away: which they are, who could take each, and settling many at once.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use harbor_core::cover::{self as choose, Class, Coach, Filled, Found, Held, Suggested, Taught};
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as Rows;
use sqlx::{Acquire, FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::cover::{Candidate, ask_for};
use super::sessions::{self, Assign, Heard, SESSION, Session, SessionChange};
use super::{By, Site, begin, bookings, event, instructors, lock_instructors, lock_schedule, optional, site, time};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::zones;

/// How many coaches are named for a class.
const BEST: usize = 3;
const AT_ONCE: usize = 50;
const LISTED: i64 = 500;

#[derive(Serialize, ToSchema, Clone, Debug, PartialEq)]
pub struct Teaches {
    pub id: Uuid,
    pub name: String,
    /// `lead`, `assistant` or `cover`.
    pub role: String,
    /// Whether they can sign in to Harbor. Without that no message reaches them.
    pub signs_in: bool,
}

/// A class that needs somebody else.
#[derive(Serialize, ToSchema)]
pub struct Uncovered {
    pub session_id: Uuid,
    /// Send it back when you settle the class, so that nobody settles it twice.
    pub version: i32,
    pub activity_id: Uuid,
    pub group_id: Uuid,
    pub name: String,
    pub kind: String,
    pub club_id: Uuid,
    pub club: String,
    pub space: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub starts_local: String,
    pub minutes: i32,
    /// `planned` or `published`.
    pub state: String,
    pub capacity: i32,
    pub booked: i32,
    pub waiting: i32,
    /// Who is away, or asked for somebody else to take it.
    pub absent: Vec<Teaches>,
    /// Who still teaches it.
    pub present: Vec<Teaches>,
    /// Its coach came off it when the rules of a time zone changed, because they teach something else then.
    pub came_off: Option<CameOff>,
    /// Nobody who is there leads it. False when only an assistant is missing.
    pub uncovered: bool,
    /// Whether you may do something about it here.
    pub can: bool,
    /// You may ask others to take it, and nothing more.
    pub only_ask: bool,
    /// Why nothing can be done about it here.
    pub problem: Option<String>,
    /// An open request for somebody to take it.
    pub cover_id: Option<Uuid>,
    /// Who was asked by name. Empty when everybody at the club who is qualified and free was asked.
    pub asked: Vec<Candidate>,
    /// Everyone booked or waiting, who would be told.
    pub people: i32,
    /// The best coaches who are free and qualified, the best one first.
    pub coaches: Vec<Suggested>,
    /// How many more would do.
    pub more: usize,
}

#[derive(Serialize, ToSchema)]
pub struct CameOff {
    pub coach: String,
    /// What they teach then.
    pub other: Option<zones::StandsThere>,
}

/// The clubs whose schedule and coaches the caller may know about.
fn sees(caller: &Caller) -> Result<Option<Vec<Uuid>>> {
    caller.clubs("schedule.read").or_else(|_| caller.clubs("schedule.write")).or_else(|_| caller.clubs("schedule.away"))
}

/// The coach the caller is, when they may say themselves that they are away.
async fn own(db: &mut PgConnection, caller: &Caller) -> Result<Option<Uuid>> {
    if caller.need_any(&["schedule.away"]).is_err() {
        return Ok(None);
    }
    Ok(sqlx::query_scalar("SELECT id FROM bookings.instructor WHERE staff_user_id = $1 AND state = 'active'").bind(caller.id()).fetch_optional(db).await?)
}

/// Splits those on a class into who is missing and who is there. `gone` counts as missing too.
fn parted(s: &Session, gone: Option<Uuid>, sign_in: &HashSet<Uuid>) -> (Vec<Teaches>, Vec<Teaches>) {
    let (absent, present): (Vec<_>, Vec<_>) = s.staff.iter().partition(|t| t.away || t.cover_id.is_some() || Some(t.instructor_id) == gone);
    let plain = |all: Vec<&sessions::Teaching>| {
        all.into_iter()
            .map(|t| Teaches { id: t.instructor_id, name: t.name.clone(), role: t.role.clone(), signs_in: sign_in.contains(&t.instructor_id) })
            .collect()
    };
    (plain(absent), plain(present))
}

/// Those of them whom a message can reach.
async fn reached(db: &mut PgConnection, ids: &[Uuid]) -> Result<HashSet<Uuid>> {
    let all: Vec<Uuid> = sqlx::query_scalar("SELECT w FROM unnest($1::uuid[]) w WHERE bookings.signs_in(w)").bind(ids).fetch_all(db).await?;
    Ok(all.into_iter().collect())
}

#[derive(FromRow)]
struct Asked {
    session_id: Uuid,
    id: Uuid,
    asked: Rows<Vec<Candidate>>,
}

/// Everything there is to know about these classes. `gone` is somebody who would be away. Coaches are looked for when `find` is set.
async fn rows(db: &mut PgConnection, caller: &Caller, all: Vec<Session>, gone: Option<Uuid>, find: bool) -> Result<Vec<Uncovered>> {
    let ids: Vec<Uuid> = all.iter().map(|s| s.id).collect();
    let clubs: Vec<Uuid> = all.iter().map(|s| s.club_id).collect();
    let me = own(db, caller).await?;
    let sites: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT id, name, time_zone FROM platform.club WHERE id = ANY($1)").bind(&clubs).fetch_all(&mut *db).await?;
    let sites: HashMap<Uuid, (String, String)> = sites.into_iter().map(|(id, name, zone)| (id, (name, zone))).collect();
    let kept: Vec<(Uuid, Option<String>)> = sqlx::query_as(fixed(format!(
        "SELECT s.id, (SELECT system FROM bookings.external_ref WHERE (kind = 'session' AND record_id = s.id) OR (kind = 'pattern' AND record_id = s.pattern_id) LIMIT 1)
         FROM bookings.session s WHERE s.id = ANY($1) AND {}",
        sessions::kept_there()
    )))
    .bind(&ids)
    .fetch_all(&mut *db)
    .await?;
    let kept: HashMap<Uuid, Option<String>> = kept.into_iter().collect();
    let covers: Vec<Asked> = sqlx::query_as(
        "SELECT r.session_id, r.id, coalesce((SELECT jsonb_agg(jsonb_build_object('id', i.id, 'name', i.name) ORDER BY i.name, i.id)
           FROM bookings.cover_asked a JOIN bookings.instructor i ON i.id = a.instructor_id WHERE a.request_id = r.id), '[]') AS asked
         FROM bookings.cover_request r WHERE r.session_id = ANY($1) AND r.state = 'open' ORDER BY r.created_at DESC, r.id",
    )
    .bind(&ids)
    .fetch_all(&mut *db)
    .await?;
    let mut covers: HashMap<Uuid, Asked> = covers.into_iter().map(|c| (c.session_id, c)).collect();
    let off: Vec<(Uuid, String, Option<Rows<zones::StandsThere>>)> = sqlx::query_as(fixed(format!(
        "SELECT DISTINCT ON (m.record_id) m.record_id, i.name, {} FROM platform.clock_mended m JOIN bookings.instructor i ON i.id = m.coach_id
         WHERE m.record_id = ANY($2) AND m.coach_id IS NOT NULL ORDER BY m.record_id, m.made_at DESC",
        zones::STANDS_THERE
    )))
    .bind(sees(caller).unwrap_or(Some(Vec::new())))
    .bind(&ids)
    .fetch_all(&mut *db)
    .await?;
    let mut off: HashMap<Uuid, CameOff> = off.into_iter().map(|(id, coach, other)| (id, CameOff { coach, other: other.map(|o| o.0) })).collect();
    let on: HashSet<Uuid> = all.iter().flat_map(|s| s.staff.iter().map(|t| t.instructor_id)).collect();
    let sign_in = reached(db, &on.into_iter().collect::<Vec<_>>()).await?;
    let mut found = if find { suggestions(db, &sees(caller)?, &all, &sites).await? } else { Vec::new() }.into_iter();
    Ok(all
        .into_iter()
        .map(|s| {
            let (absent, present) = parted(&s, gone, &sign_in);
            let writes = caller.need_at("schedule.write", s.club_id).is_ok();
            let mine = me.is_some_and(|me| s.staff.iter().any(|t| t.instructor_id == me));
            let problem = match kept.get(&s.id) {
                Some(system) => Some(sessions::kept_in(system.as_deref())),
                None if writes || mine => None,
                None => Some("Your role does not let you change the schedule of this club.".into()),
            };
            let cover = covers.remove(&s.id);
            let Found { coaches, more } = found.next().unwrap_or_default();
            let uncovered = s.needs_coach && present.iter().all(|t| t.role == "assistant");
            Uncovered {
                came_off: off.remove(&s.id).filter(|_| uncovered && absent.is_empty()),
                uncovered,
                can: problem.is_none(),
                only_ask: problem.is_none() && !writes,
                problem,
                cover_id: cover.as_ref().map(|c| c.id),
                asked: cover.map(|c| c.asked.0).unwrap_or_default(),
                people: s.taken + s.waiting,
                club: sites.get(&s.club_id).map(|c| c.0.clone()).unwrap_or_default(),
                session_id: s.id,
                version: s.version,
                activity_id: s.activity_id,
                group_id: s.group_id,
                name: s.name,
                kind: s.kind,
                club_id: s.club_id,
                space: s.space,
                starts_at: s.starts_at,
                starts_local: s.starts_local,
                minutes: s.minutes,
                state: s.state,
                capacity: s.capacity,
                booked: s.taken,
                waiting: s.waiting,
                absent,
                present,
                coaches,
                more,
            }
        })
        .collect())
}

#[derive(Deserialize)]
struct Club {
    id: Uuid,
    name: String,
}
#[derive(FromRow)]
struct CoachRow {
    id: Uuid,
    name: String,
    clubs: Rows<Vec<Club>>,
    holds: Rows<Vec<Held>>,
    hours: Rows<Vec<choose::Hours>>,
    signs_in: bool,
}

/// The best coaches for each of these classes. Whoever works at the club of a class is looked at, and whoever works at a club
/// that shares a coach with it, as far as the caller may know of them.
async fn suggestions(db: &mut PgConnection, sees: &Option<Vec<Uuid>>, all: &[Session], sites: &HashMap<Uuid, (String, String)>) -> Result<Vec<Found>> {
    let (Some(first), Some(last)) = (all.iter().map(|s| s.starts_at).min(), all.iter().map(|s| s.ends_at).max()) else { return Ok(Vec::new()) };
    let activities: Vec<Uuid> = all.iter().map(|s| s.activity_id).collect::<HashSet<_>>().into_iter().collect();
    let clubs: Vec<Uuid> = sites.keys().copied().collect();
    let needs: Vec<(Uuid, Uuid, i32)> =
        sqlx::query_as("SELECT id, qualification_id, qualification_level FROM bookings.activity WHERE id = ANY($1) AND qualification_id IS NOT NULL")
            .bind(&activities)
            .fetch_all(&mut *db)
            .await?;
    let needs: HashMap<Uuid, (Uuid, i32)> = needs.into_iter().map(|(id, kind, level)| (id, (kind, level))).collect();
    let zones: HashMap<Uuid, Zone> = sites.iter().map(|(id, c)| Ok((*id, time::zone(&c.1)?))).collect::<Result<_>>()?;
    let classes: Vec<Class> = all
        .iter()
        .map(|s| {
            let zone = zones[&s.club_id];
            let midnight = s.on_date.and_time(chrono::NaiveTime::MIN);
            let minute = |t| (time::local(zone, t) - midnight).num_minutes() as i32;
            Class {
                id: s.id,
                club: s.club_id,
                activity: s.activity_id,
                needs: needs.get(&s.activity_id).copied(),
                starts: s.starts_at,
                ends: s.ends_at,
                date: s.on_date,
                day: time::span(zone, s.on_date, s.on_date),
                weekday: time::weekday(s.on_date),
                from_minute: minute(s.starts_at),
                to_minute: minute(s.ends_at),
                not: s.staff.iter().map(|t| t.instructor_id).collect(),
            }
        })
        .collect();
    let coaches: Vec<CoachRow> = sqlx::query_as(
        "WITH near AS (SELECT unnest($1::uuid[]) AS club_id UNION SELECT b.club_id FROM bookings.instructor_club a
           JOIN bookings.instructor_club b ON b.instructor_id = a.instructor_id AND b.live WHERE a.club_id = ANY($1) AND a.live)
         SELECT i.id, i.name, bookings.signs_in(i.id) AS signs_in,
           (SELECT jsonb_agg(jsonb_build_object('id', c.id, 'name', c.name) ORDER BY c.name, c.id) FROM bookings.instructor_club ic JOIN platform.club c ON c.id = ic.club_id
             WHERE ic.instructor_id = i.id AND ic.live AND ($2::uuid[] IS NULL OR c.id = ANY($2))) AS clubs,
           coalesce((SELECT jsonb_agg(jsonb_build_object('kind', q.qualification_id, 'level', q.level, 'club', q.club_id, 'until', q.expires_on))
             FROM bookings.instructor_qualification q WHERE q.instructor_id = i.id AND q.ended_at IS NULL), '[]') AS holds,
           coalesce((SELECT jsonb_agg(jsonb_build_object('club', h.club_id, 'weekday', h.weekday, 'from', (extract(epoch FROM h.from_time) / 60)::int,
             'to', (extract(epoch FROM h.to_time) / 60)::int)) FROM bookings.instructor_hours h WHERE h.instructor_id = i.id AND h.ended_at IS NULL), '[]') AS hours
         FROM bookings.instructor i WHERE i.state = 'active'
           AND EXISTS (SELECT 1 FROM bookings.instructor_club ic WHERE ic.instructor_id = i.id AND ic.live AND ic.club_id IN (SELECT club_id FROM near))
           AND EXISTS (SELECT 1 FROM bookings.instructor_club ic WHERE ic.instructor_id = i.id AND ic.live AND ($2::uuid[] IS NULL OR ic.club_id = ANY($2)))",
    )
    .bind(&clubs)
    .bind(sees)
    .fetch_all(&mut *db)
    .await?;
    let ids: Vec<Uuid> = coaches.iter().map(|c| c.id).collect();
    // A day more on each side holds the whole day of the first class and of the last, in every time zone.
    let filled: Vec<(Uuid, DateTime<Utc>, DateTime<Utc>, Option<Uuid>)> = sqlx::query_as(
        "SELECT u.instructor_id, lower(u.during), upper(u.during), s.club_id FROM bookings.instructor_use u
         LEFT JOIN bookings.session_staff st ON st.id = u.source_id AND u.teaches LEFT JOIN bookings.session s ON s.id = st.session_id
         WHERE u.live AND u.instructor_id = ANY($1) AND u.during && tstzrange($2, $3)",
    )
    .bind(&ids)
    .bind(first - Duration::days(1))
    .bind(last + Duration::days(1))
    .fetch_all(&mut *db)
    .await?;
    let mut busy: HashMap<Uuid, Vec<Filled>> = HashMap::new();
    for (who, from, to, club) in filled {
        busy.entry(who).or_default().push(Filled { from, to, club });
    }
    let taught: Vec<(Uuid, Uuid, Uuid, i64)> = sqlx::query_as(
        "SELECT st.instructor_id, s.activity_id, s.club_id, count(*) FROM (SELECT id, platform.today(id) AS today FROM platform.club WHERE id = ANY($1) OFFSET 0) c
         JOIN bookings.session s ON s.club_id = c.id AND s.on_date >= c.today - 57 JOIN bookings.session_staff st ON st.session_id = s.id AND st.removed_at IS NULL
         WHERE s.activity_id = ANY($2) AND s.starts_at BETWEEN now() - interval '56 days' AND now()
           AND s.state = 'published' AND st.role <> 'assistant' GROUP BY 1, 2, 3",
    )
    .bind(&clubs)
    .bind(&activities)
    .fetch_all(&mut *db)
    .await?;
    let taught: Taught = taught.into_iter().map(|(who, activity, club, n)| ((who, activity, club), n)).collect();
    let coaches: Vec<Coach> = coaches
        .into_iter()
        .map(|c| Coach {
            clubs: c.clubs.0.into_iter().map(|c| (c.id, c.name)).collect(),
            holds: c.holds.0,
            hours: c.hours.0,
            signs_in: c.signs_in,
            filled: busy.remove(&c.id).unwrap_or_default(),
            id: c.id,
            name: c.name,
        })
        .collect();
    Ok(choose::suggest(&classes, &coaches, &taught, BEST))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AwaySpan {
    /// Days on the calendar of the instructor's first club.
    pub first_day: NaiveDate,
    pub last_day: NaiveDate,
    /// When it begins on the first day, such as `12:00`. The whole day when it is left out.
    pub from_time: Option<String>,
    /// When it ends on the last day.
    pub to_time: Option<String>,
}

/// What an absence would leave to do.
#[derive(Serialize, ToSchema)]
pub struct AwayPreview {
    pub instructor_id: Uuid,
    pub name: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub starts_local: String,
    pub ends_local: String,
    pub time_zone: String,
    /// Every class of theirs from now on within that time, soonest first.
    pub classes: Vec<Uncovered>,
    /// How many more there are at clubs you may not see.
    pub elsewhere: usize,
}

/// Look at what an absence would leave to do. Nothing is changed.
#[utoipa::path(get, path = "/v1/instructors/{id}/away/preview", operation_id = "previewInstructorAway", tag = "Instructors", params(("id" = Uuid, Path), AwaySpan),
    responses((status = 200, body = AwayPreview), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<AwaySpan>) -> Result<Json<AwayPreview>> {
    caller.need_any(&["schedule.write", "schedule.away"])?;
    let mut db = app.pool.acquire().await?;
    let who = instructors::one(&mut db, id).await?;
    instructors::may_be_away(&caller, &who, "instructor")?;
    if (q.last_day - q.first_day).num_days() > 366 {
        return Err(Error::invalid("last_day", "Look at most a year ahead at a time."));
    }
    let (home, from, to) = instructors::away_span(&mut db, &who, (q.first_day, q.last_day), (q.from_time.as_deref(), q.to_time.as_deref())).await?;
    let now = Utc::now();
    let mut all = instructors::sessions_of(&mut db, id, from.max(now), to).await?;
    all.retain(|s| s.starts_at > now);
    let every = all.len();
    if !instructors::is_own(&caller, &who) {
        let clubs = sees(&caller)?;
        all.retain(|s| clubs.as_ref().is_none_or(|c| c.contains(&s.club_id)));
    }
    let elsewhere = every - all.len();
    let classes = rows(&mut db, &caller, all, Some(id), true).await?;
    Ok(Json(AwayPreview {
        instructor_id: id,
        name: who.name,
        starts_at: from,
        ends_at: to,
        starts_local: time::write(home.zone, from),
        ends_local: time::write(home.zone, to),
        time_zone: home.zone.name().into(),
        classes,
        elsewhere,
    }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UncoveredFind {
    /// Every club whose schedule you look after when it is left out. Coaches are suggested for one club at a time only.
    pub club_id: Option<Uuid>,
    /// Today when it is left out.
    pub from: Option<NaiveDate>,
    /// Two weeks in all when it is left out, and 45 days at most.
    pub to: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct UncoveredClasses {
    /// Soonest first, and 500 at most.
    pub classes: Vec<Uncovered>,
    /// How many there are in all.
    pub total: i64,
}

/// Classes from now on that need somebody else: nobody was put on them, whoever was is away, or somebody asked for cover.
#[utoipa::path(get, path = "/v1/schedule/uncovered", operation_id = "listUncovered", tag = "Instructors", params(UncoveredFind),
    responses((status = 200, body = UncoveredClasses), (status = 422, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<UncoveredFind>) -> Result<Json<UncoveredClasses>> {
    let mut clubs = caller.clubs("schedule.write")?;
    let mut db = app.pool.acquire().await?;
    if let Some(club) = q.club_id {
        caller.need_at("schedule.write", club)?;
        clubs = Some(vec![club]);
    }
    let clubs: Vec<Uuid> = match clubs {
        Some(clubs) => clubs,
        None => sqlx::query_scalar("SELECT id FROM platform.club").fetch_all(&mut *db).await?,
    };
    let from = match q.from {
        Some(day) => day,
        None => crate::db::today(&mut db, q.club_id).await?,
    };
    let to = q.to.unwrap_or(from + chrono::Days::new(13));
    if to < from || (to - from).num_days() > 45 {
        return Err(Error::invalid("to", "Ask for 1 to 45 days at a time."));
    }
    let ids: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT s.id, count(*) OVER () FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id
         WHERE s.club_id = ANY($1) AND s.on_date BETWEEN $2 AND $3 AND s.starts_at > now() AND s.state <> 'cancelled'
           AND (EXISTS (SELECT 1 FROM bookings.cover_request r WHERE r.session_id = s.id AND r.state = 'open')
             OR (s.home_team_id IS NULL AND (a.kind NOT IN ('league', 'open_time') OR a.qualification_id IS NOT NULL)
               AND NOT EXISTS (SELECT 1 FROM bookings.session_staff st WHERE st.session_id = s.id AND st.removed_at IS NULL AND st.role <> 'assistant'
                 AND NOT bookings.is_away(st.instructor_id, s.starts_at, s.ends_at))))
         ORDER BY s.starts_at, s.id LIMIT $4",
    )
    .bind(&clubs)
    .bind(from)
    .bind(to)
    .bind(LISTED)
    .fetch_all(&mut *db)
    .await?;
    let total = ids.first().map_or(0, |r| r.1);
    let ids: Vec<Uuid> = ids.into_iter().map(|r| r.0).collect();
    let all = sqlx::query_as(fixed(format!("{SESSION} WHERE s.id = ANY($1) ORDER BY s.starts_at, s.id"))).bind(&ids).fetch_all(&mut *db).await?;
    let classes = rows(&mut db, &caller, all, None, q.club_id.is_some()).await?;
    Ok(Json(UncoveredClasses { classes, total }))
}

/// What to do about one class.
#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = SettleClass)]
pub struct Settle {
    pub session_id: Uuid,
    /// The version you looked at. When somebody was faster, the class is left as it is and you hear who.
    pub version: i32,
    /// `assign`, `ask` or `cancel`.
    pub action: String,
    /// For `assign`: who takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructor_id: Option<Uuid>,
    /// For `ask`: who is asked. Everybody at the club who is qualified and free when it is empty.
    #[serde(default)]
    pub ask: Vec<Uuid>,
    /// For `cancel`: why, told to everyone booked. For `assign`: why somebody without the qualification takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// For `ask`: a line for those who are asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Tell everyone booked or waiting. Nobody is told when it is left out.
    #[serde(default)]
    pub tell_members: bool,
    /// Tell the coach who takes it and whoever could not teach it, or those who are asked. Nobody is told when it is left out.
    #[serde(default)]
    pub tell_coaches: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SettleMany {
    /// 1 to 50, each of them once. Send more in parts, so that what is done can be shown.
    pub classes: Vec<Settle>,
    /// When you send more than 50 in parts: what holds the parts together, so that each coach gets one message about all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<SettleSet>,
}

#[derive(Serialize, Deserialize, ToSchema, Clone)]
pub struct SettleSet {
    /// Any new id, the same in every part.
    pub id: Uuid,
    /// Whether another part follows. Coaches are told after the last one, or 5 minutes after the newest when none follows.
    pub more: bool,
}

/// What came of one class.
#[derive(Serialize, ToSchema, Default)]
pub struct SettledClass {
    pub session_id: Uuid,
    /// Empty when there is no such class for you.
    pub name: Option<String>,
    pub starts_local: Option<String>,
    pub action: String,
    pub done: bool,
    /// Why it was left as it is.
    pub why: Option<String>,
    /// The field at fault, when there is one.
    pub field: Option<String>,
    /// Who teaches it now.
    pub coach: Option<String>,
    pub version: Option<i32>,
    /// How many people booked or waiting are to be told.
    pub told_members: i32,
    /// How many coaches are to be told: who takes it and who could not teach it, or everybody asked. Whoever cannot sign in is not counted.
    pub told_coaches: i32,
}

#[derive(Serialize, ToSchema)]
pub struct SettledClasses {
    pub done: usize,
    pub refused: usize,
    /// One for each class, in the order they were sent.
    pub classes: Vec<SettledClass>,
}

/// Settle classes that need somebody else: give each to a coach, ask several, or cancel it.
/// Each class is settled whole or left as it is, and one that is refused does not hold up the others.
#[utoipa::path(post, path = "/v1/schedule/uncovered", operation_id = "settleUncovered", tag = "Instructors", request_body = SettleMany,
    responses((status = 200, body = SettledClasses), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<SettleMany>) -> Result<Answer> {
    caller.need_any(&["schedule.write", "schedule.away"])?;
    let Json(body) = body?;
    if !(1..=AT_ONCE).contains(&body.classes.len()) {
        return Err(Error::invalid("classes", format!("Send 1 to {AT_ONCE} classes at a time.")));
    }
    let ids: HashSet<Uuid> = body.classes.iter().map(|c| c.session_id).collect();
    if ids.len() < body.classes.len() {
        return Err(Error::invalid("classes", "A class is in here twice."));
    }
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/schedule/uncovered");
    let tx = &mut change.tx;
    let me = own(tx, &caller).await?;
    let ids: Vec<Uuid> = ids.into_iter().collect();
    lock(tx, &ids, body.classes.iter().filter_map(|c| c.instructor_id)).await?;
    let mut held = Together::read(tx, &caller, &ids, &body.classes).await?;
    let request = Uuid::now_v7();
    let set = match &body.set {
        Some(set) => begin_set(tx, &caller, set.id).await?,
        None => request,
    };
    let part = Part { request, set };
    let mut classes = Vec::new();
    let mut clubs: BTreeMap<Uuid, [i64; 3]> = BTreeMap::new();
    for c in &body.classes {
        let mut out = SettledClass { session_id: c.session_id, action: c.action.clone(), ..Default::default() };
        let mut one = tx.begin().await?;
        match settle_one(&mut one, &caller, me, &mut held, c, part, &mut out).await {
            Ok(club) => {
                one.commit().await?;
                out.done = true;
                let counts = clubs.entry(club).or_default();
                counts[["assign", "ask", "cancel"].iter().position(|a| *a == c.action).unwrap_or_default()] += 1;
            }
            Err(Error::Told(problem)) => {
                one.rollback().await?;
                (out.why, out.field) = (Some(problem.detail), problem.field);
                (out.coach, out.version, out.told_members, out.told_coaches) = (None, None, 0, 0);
            }
            Err(e) => return Err(e),
        }
        classes.push(out);
    }
    for (club, [given, asked, cancelled]) in clubs {
        let about =
            json!({ "count": given + asked + cancelled, "given": given, "asked": asked, "cancelled": cancelled, "part_of": part.request, "club_id": club });
        audit(tx, &caller.actor(), "cover.settled", ("club", club), None, None, Some(about)).await?;
    }
    bookings::tell_together(tx, &By::from(caller.actor()).at_once(request), false).await?;
    let done = classes.iter().filter(|c| c.done).count();
    match &body.set {
        None if done > 0 => tell_of_set(tx, &caller.actor(), part.set, done as i32).await?,
        None => {}
        Some(set) => add_to_set(tx, part.set, done as i32, set.more).await?,
    }
    let answer = Answer::new(StatusCode::OK, 1, &SettledClasses { done, refused: classes.len() - done, classes })?;
    change.finish(&app, answer).await
}

/// The set a part belongs to. A part that comes after its set has ended begins a new one.
pub(super) async fn begin_set(tx: &mut PgConnection, caller: &Caller, set: Uuid) -> Result<Uuid> {
    Ok(sqlx::query_scalar(
        "INSERT INTO bookings.settling (id, set_id, by_id, actor) VALUES ($1, $2, $3, $4)
         ON CONFLICT (set_id, by_id) WHERE ended_at IS NULL DO UPDATE SET touched_at = now() RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(set)
    .bind(caller.id())
    .bind(caller.actor())
    .fetch_one(tx)
    .await?)
}

/// Counts what one part did, and ends the set after the last.
pub(super) async fn add_to_set(tx: &mut PgConnection, set: Uuid, done: i32, more: bool) -> Result<()> {
    sqlx::query("UPDATE bookings.settling SET classes = classes + $2 WHERE id = $1").bind(set).bind(done).execute(&mut *tx).await?;
    if more { Ok(()) } else { end_set(tx, set).await }
}

async fn end_set(tx: &mut PgConnection, set: Uuid) -> Result<()> {
    let (actor, classes): (Value, i32) =
        sqlx::query_as("UPDATE bookings.settling SET ended_at = now() WHERE id = $1 RETURNING actor, classes").bind(set).fetch_one(&mut *tx).await?;
    if classes > 0 {
        tell_of_set(tx, &actor, set, classes).await?;
    }
    Ok(())
}

async fn tell_of_set(tx: &mut PgConnection, actor: &Value, set: Uuid, classes: i32) -> Result<()> {
    crate::change::event(tx, actor, "cover.settled", ("settling", set), 1, json!({ "part_of": set, "count": classes })).await
}

/// Ends the sets of which no part came any more, such as when the page was closed halfway. Says whether there was one.
pub async fn end_sets_left_open(app: &App) -> Result<bool> {
    let mut tx = app.pool.begin().await?;
    let left: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM bookings.settling WHERE ended_at IS NULL AND touched_at < now() - interval '5 minutes' ORDER BY id FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await?;
    for set in &left {
        end_set(&mut tx, *set).await?;
    }
    tx.commit().await?;
    Ok(!left.is_empty())
}

/// What holds together the lines in the activity log of one request, and the events of all its parts.
#[derive(Clone, Copy)]
pub struct Part {
    pub request: Uuid,
    pub set: Uuid,
}

/// Holds the clubs, then the coaches, then the classes, each in the order of their ids, as everywhere in the schedule.
async fn lock(tx: &mut PgConnection, ids: &[Uuid], coaches: impl Iterator<Item = Uuid>) -> Result<()> {
    let clubs: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT club_id FROM bookings.session WHERE id = ANY($1) ORDER BY club_id").bind(ids).fetch_all(&mut *tx).await?;
    for club in clubs {
        lock_schedule(tx, club).await?;
    }
    let mut who: Vec<Uuid> = sqlx::query_scalar("SELECT DISTINCT instructor_id FROM bookings.session_staff WHERE session_id = ANY($1) AND removed_at IS NULL")
        .bind(ids)
        .fetch_all(&mut *tx)
        .await?;
    who.extend(coaches);
    lock_instructors(tx, &who).await?;
    sqlx::query("SELECT 1 FROM bookings.session WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(ids).execute(tx).await?;
    Ok(())
}

/// What is the same for all classes of one request, read once while they are held.
struct Together {
    sessions: HashMap<Uuid, Session>,
    /// Classes for which others are asked already.
    asked: HashSet<Uuid>,
    /// Coaches of the request whom the caller can know of.
    known: HashSet<Uuid>,
    sites: HashMap<Uuid, Site>,
}

impl Together {
    async fn read(db: &mut PgConnection, caller: &Caller, ids: &[Uuid], classes: &[Settle]) -> Result<Self> {
        let all: Vec<Session> = sqlx::query_as(fixed(format!("{SESSION} WHERE s.id = ANY($1)"))).bind(ids).fetch_all(&mut *db).await?;
        let mut sites = HashMap::new();
        for s in &all {
            if let Entry::Vacant(new) = sites.entry(s.club_id) {
                new.insert(site(&mut *db, s.club_id).await?);
            }
        }
        let asked: Vec<Uuid> = sqlx::query_scalar("SELECT session_id FROM bookings.cover_request WHERE session_id = ANY($1) AND state = 'open'")
            .bind(ids)
            .fetch_all(&mut *db)
            .await?;
        let coaches: Vec<Uuid> = classes.iter().flat_map(|c| c.ask.iter().copied().chain(c.instructor_id)).collect();
        let known: Vec<Uuid> = sqlx::query_scalar(
            "SELECT i.id FROM bookings.instructor i WHERE i.id = ANY($1) AND i.state = 'active'
               AND ($2::uuid[] IS NULL OR EXISTS (SELECT 1 FROM bookings.instructor_club c WHERE c.instructor_id = i.id AND c.live AND c.club_id = ANY($2)))",
        )
        .bind(coaches)
        .bind(sees(caller)?)
        .fetch_all(db)
        .await?;
        Ok(Self { sessions: all.into_iter().map(|s| (s.id, s)).collect(), asked: asked.into_iter().collect(), known: known.into_iter().collect(), sites })
    }

    /// Refuses a coach the caller cannot know of.
    fn knows(&self, ids: &[Uuid], field: &str) -> Result<()> {
        if ids.iter().all(|id| self.known.contains(id)) { Ok(()) } else { Err(Error::invalid(field, "There is no such coach, or they no longer teach.")) }
    }

    fn site(&self, club: Uuid) -> Result<&Site> {
        self.sites.get(&club).ok_or_else(|| Error::not_found("club"))
    }
}

/// What somebody else did to the class in the meantime.
fn overtaken(s: &Session, asked: bool, present: &[Teaches]) -> Error {
    Error::conflict(if s.state == "cancelled" {
        "It was cancelled a moment ago.".into()
    } else if asked {
        "Others were asked a moment ago.".into()
    } else if let Some(t) = present.iter().find(|t| t.role != "assistant") {
        format!("{} teaches it now.", t.name)
    } else {
        "It was changed a moment ago. Look at it again.".into()
    })
}

/// Does what was asked for one class and answers its club. The caller holds everything it touches.
async fn settle_one(
    tx: &mut PgConnection,
    caller: &Caller,
    me: Option<Uuid>,
    held: &mut Together,
    c: &Settle,
    part: Part,
    out: &mut SettledClass,
) -> Result<Uuid> {
    let members = By::telling(caller.actor(), c.tell_members).at_once(part.request);
    let coaches = By::telling(caller.actor(), c.tell_coaches);
    let s = held.sessions.remove(&c.session_id).ok_or_else(|| Error::not_found("session"))?;
    let mine = me.filter(|me| s.staff.iter().any(|t| t.instructor_id == *me));
    let writes = caller.need_of("schedule.write", s.club_id, "session");
    if mine.is_none() && writes.is_err() {
        let known = sees(caller)?.is_none_or(|clubs| clubs.contains(&s.club_id));
        return Err(if known { Error::forbidden("Your role does not let you change the schedule of this club.") } else { Error::not_found("session") });
    }
    (out.name, out.starts_local) = (Some(s.name.clone()), Some(s.starts_local.clone()));
    let (absent, present) = parted(&s, mine.filter(|_| writes.is_err()), &HashSet::new());
    let asked = held.asked.contains(&s.id);
    if s.version != c.version || s.state == "cancelled" {
        return Err(overtaken(&s, asked, &present));
    }
    if s.starts_at <= Utc::now() {
        return Err(Error::conflict("This class has already started."));
    }
    sessions::may_change(tx, &coaches, &s).await?;
    let people = if s.state == "published" { s.taken + s.waiting } else { 0 };
    match c.action.as_str() {
        "ask" => {
            if asked {
                return Err(overtaken(&s, true, &present));
            }
            let missing = absent.iter().find(|t| t.role != "assistant").or(absent.first()).map(|t| t.id);
            if missing.is_none() && present.iter().any(|t| t.role != "assistant") {
                return Err(overtaken(&s, false, &present));
            }
            held.knows(&c.ask, "ask")?;
            let cover = ask_for(tx, &coaches, &s, missing, &c.ask, optional(&c.note), Some(part)).await?;
            if let Some(id) = c.ask.iter().find(|id| !cover.candidates.iter().any(|x| x.id == **id)) {
                return Err(Error::invalid("ask", cannot(tx, held.site(s.club_id)?, &s, *id).await?));
            }
            if cover.candidates.is_empty() {
                return Err(Error::invalid("ask", "Nobody at this club who is qualified is free then."));
            }
            out.version = Some(s.version + 1);
            if c.tell_coaches {
                let offered: Vec<Uuid> = cover.candidates.iter().map(|x| x.id).collect();
                out.told_coaches = reached(tx, &offered).await?.len() as i32;
            }
        }
        "assign" | "cancel" if writes.is_err() => {
            return Err(Error::forbidden("You may ask others to take your class. Giving it away or cancelling it takes a manager."));
        }
        "assign" => {
            let id = c.instructor_id.ok_or_else(|| Error::invalid("instructor_id", "Choose who takes it."))?;
            if absent.iter().any(|t| t.id == id) {
                return Err(Error::invalid("instructor_id", "This is who cannot teach it."));
            }
            let leads = |all: &[Teaches]| all.iter().any(|t| t.role != "assistant");
            if absent.is_empty() && leads(&present) {
                return Err(overtaken(&s, false, &present));
            }
            held.knows(&[id], "instructor_id")?;
            let role = match (leads(&present), absent.is_empty()) {
                (true, _) => "assistant",
                (_, true) => "lead",
                _ => "cover",
            };
            let mut staff = vec![Assign { instructor_id: id, role: Some(role.into()), reason: optional(&c.reason) }];
            staff.extend(s.staff.iter().filter(|t| t.instructor_id != id && present.iter().any(|p| p.id == t.instructor_id)).map(|t| Assign {
                instructor_id: t.instructor_id,
                role: Some(t.role.clone()),
                reason: t.reason.clone(),
            }));
            let with = SessionChange { staff: Some(staff), tell_members: Some(c.tell_members), ..Default::default() };
            let after = sessions::alter(tx, &members, held.site(s.club_id)?, &s, &with, true).await?;
            let coach = after.staff.iter().find(|t| t.instructor_id == id).map(|t| t.name.clone());
            let instead: Vec<Uuid> = absent.iter().map(|t| t.id).collect();
            let names: Vec<&str> = absent.iter().map(|t| t.name.as_str()).collect();
            let about = json!({
                "name": s.name, "starts_local": s.starts_local, "instructor": coach, "instead_of": Some(names.join(", ")).filter(|n| !n.is_empty()),
                "reason": optional(&c.reason), "part_of": part.request,
            });
            audit(tx, &coaches, "cover.given", ("session", s.id), None, None, Some(about)).await?;
            let data = json!({ "club_id": s.club_id, "session_id": s.id, "instructor_id": id, "instead_of": &instead, "part_of": part.set });
            event(tx, &coaches, "session.covered", ("session", s.id), after.version, data).await?;
            (out.coach, out.version) = (coach, Some(after.version));
            out.told_members = if c.tell_members { people } else { 0 };
            if c.tell_coaches {
                let both: Vec<Uuid> = instead.iter().copied().chain([id]).collect();
                out.told_coaches = reached(tx, &both).await?.len() as i32;
            }
        }
        "cancel" => {
            let reason = super::filled("reason", c.reason.as_deref().unwrap_or_default())?;
            sessions::call_off(tx, &members, &s, &reason, c.tell_coaches.then_some(Heard { part_of: Some(part.set) })).await?;
            let about: Value =
                json!({ "name": s.name, "starts_local": s.starts_local, "reason": reason, "booked": s.taken, "waiting": s.waiting, "part_of": part.request });
            audit(tx, &members, "session.cancelled", ("session", s.id), None, None, Some(about)).await?;
            out.version = Some(s.version + 1);
            out.told_members = if c.tell_members { people } else { 0 };
            if c.tell_coaches {
                out.told_coaches = reached(tx, &s.staff.iter().map(|t| t.instructor_id).collect::<Vec<_>>()).await?.len() as i32;
            }
        }
        _ => return Err(Error::invalid("action", "Choose assign, ask or cancel.")),
    }
    Ok(s.club_id)
}

/// Why this coach cannot take the class, in words.
async fn cannot(tx: &mut PgConnection, club: &Site, s: &Session, who: Uuid) -> Result<String> {
    if let Some(why) = sessions::instructor_busy(tx, club, who, (s.starts_at, s.ends_at), Uuid::nil(), false).await? {
        return Ok(why);
    }
    let unfit = instructors::not_qualified(tx, who, s.activity_id, s.club_id, s.on_date).await?;
    Ok(unfit.unwrap_or_else(|| "They cannot take it.".into()))
}
