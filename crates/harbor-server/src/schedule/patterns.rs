//! Weekly patterns: sessions made some weeks ahead, and kept that far ahead every day.

use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{Days, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::sessions::{self, Assign, Heard, Make, SessionChange};
use super::{By, Said, Site, begin, bookings, changed_id, event, filled, instructors, lock_instructors, lock_schedule, minutes, programs, site, time, within};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, audit};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

#[derive(Serialize, FromRow, ToSchema, Clone, Debug)]
pub struct Pattern {
    pub id: Uuid,
    pub activity_id: Uuid,
    pub group_id: Uuid,
    pub name: String,
    pub club_id: Uuid,
    pub space_id: Option<Uuid>,
    pub space: Option<String>,
    pub offering_id: Option<Uuid>,
    pub part_id: Option<Uuid>,
    /// Monday is 1 and Sunday is 7.
    pub weekdays: Vec<i32>,
    /// On the club's own clock, such as `18:00`.
    pub at_time: String,
    pub minutes: i32,
    pub capacity: i32,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub weeks_ahead: i32,
    /// Minutes the room is kept free before and after each of them, when they were chosen for this pattern. Empty when it takes what the room and the activity ask for.
    pub setup_minutes: Option<i32>,
    pub turnover_minutes: Option<i32>,
    /// Its sessions are seen at once, without a review.
    pub publishes: bool,
    /// Harbor makes its sessions. False while it is still kept in another system.
    pub makes: bool,
    pub made_through: Option<NaiveDate>,
    /// Someone has to teach it. A game or open time needs nobody.
    pub needs_coach: bool,
    #[schema(value_type = Vec<sessions::Teaching>)]
    pub staff: sqlx::types::Json<Vec<sessions::Teaching>>,
    /// Dates from today on that could not be filled as asked.
    #[schema(value_type = Vec<Gap>)]
    pub gaps: sqlx::types::Json<Vec<Gap>>,
    pub version: i32,
}

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug, PartialEq)]
pub struct Gap {
    pub on_date: NaiveDate,
    pub why: String,
}

const PATTERN: &str = "SELECT p.id, p.activity_id, a.group_id, coalesce(o.name, a.name) AS name, p.club_id, p.space_id, sp.name AS space, p.offering_id, p.part_id, p.weekdays,
     to_char(p.at_time, 'HH24:MI') AS at_time, p.minutes, p.capacity, p.starts_on, p.ends_on, p.weeks_ahead, p.setup_minutes, p.turnover_minutes, p.publishes, p.makes, p.made_through, p.version,
     (a.kind NOT IN ('league', 'open_time') OR a.qualification_id IS NOT NULL) AS needs_coach,
     coalesce((SELECT jsonb_agg(jsonb_build_object('instructor_id', i.id, 'name', i.name, 'role', s.role, 'reason', s.reason, 'away', false) ORDER BY s.role = 'assistant', i.name)
       FROM bookings.pattern_staff s JOIN bookings.instructor i ON i.id = s.instructor_id WHERE s.pattern_id = p.id AND s.live), '[]') AS staff,
     coalesce((SELECT jsonb_agg(jsonb_build_object('on_date', g.on_date, 'why', g.why) ORDER BY g.on_date) FROM bookings.pattern_gap g
       WHERE g.pattern_id = p.id AND g.on_date >= platform.today(p.club_id) AND (p.ends_on IS NULL OR g.on_date <= p.ends_on)
         AND NOT EXISTS (SELECT 1 FROM bookings.session s WHERE s.pattern_id = p.id AND s.pattern_date = g.on_date
           AND (s.state = 'cancelled' OR EXISTS (SELECT 1 FROM bookings.session_staff WHERE session_id = s.id AND removed_at IS NULL)))), '[]') AS gaps
   FROM bookings.pattern p JOIN bookings.activity a ON a.id = p.activity_id LEFT JOIN bookings.space sp ON sp.id = p.space_id LEFT JOIN bookings.offering o ON o.id = p.offering_id";

async fn one(db: &mut PgConnection, id: Uuid) -> Result<Pattern> {
    sqlx::query_as(fixed(format!("{PATTERN} WHERE p.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("pattern"))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PatternFind {
    pub club_id: Uuid,
}

/// A club's weekly patterns that are still running.
#[utoipa::path(get, path = "/v1/schedule/patterns", operation_id = "listPatterns", tag = "Schedule", params(PatternFind), responses((status = 200, body = [Pattern])))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<PatternFind>) -> Result<Json<Vec<Pattern>>> {
    caller.need_at("schedule.read", q.club_id)?;
    let sql = format!("{PATTERN} WHERE p.club_id = $1 AND (p.ends_on IS NULL OR p.ends_on >= platform.today(p.club_id)) ORDER BY p.weekdays, p.at_time, p.id");
    Ok(Json(sqlx::query_as(fixed(sql)).bind(q.club_id).fetch_all(&app.pool).await?))
}

/// What a change to a pattern did, or would do.
#[derive(Serialize, ToSchema, Default)]
pub struct PatternResult {
    /// Empty when this was only a look at the effect.
    pub pattern: Option<Pattern>,
    pub made: Vec<NaiveDate>,
    /// Sessions whose time, room or instructor changed, and how many people are booked in them.
    pub changed: i64,
    pub booked: i64,
    pub cancelled: i64,
    pub gaps: Vec<Gap>,
}

#[derive(Serialize, Deserialize, ToSchema, Clone)]
pub struct NewPattern {
    pub activity_id: Uuid,
    pub club_id: Uuid,
    pub space_id: Option<Uuid>,
    pub offering_id: Option<Uuid>,
    pub part_id: Option<Uuid>,
    /// Monday is 1 and Sunday is 7.
    pub weekdays: Vec<i32>,
    /// On the club's own clock, such as `18:00`. It stays that through every clock change.
    pub at_time: String,
    pub minutes: Option<i32>,
    pub capacity: Option<i32>,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    /// How many weeks ahead sessions are made. Eight when it is left out.
    pub weeks_ahead: Option<i32>,
    /// Minutes to keep the room free before each of them. What the room asks for when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<i32>,
    /// Minutes to keep the room free after each of them. When it is left out, what the room or the activity asks for, whichever is longer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turnover_minutes: Option<i32>,
    #[serde(default)]
    pub publishes: bool,
    #[serde(default)]
    pub staff: Vec<Assign>,
    /// Only say what would happen.
    #[serde(default)]
    pub dry_run: bool,
}

pub fn weekdays(days: &[i32]) -> Result<Vec<i32>> {
    let mut days = days.to_vec();
    days.sort();
    days.dedup();
    if days.is_empty() || days.iter().any(|d| !(1..=7).contains(d)) {
        return Err(Error::invalid("weekdays", "Choose at least one day of the week."));
    }
    Ok(days)
}

/// The patterns of a program that made anything, for copying them into its next season.
pub async fn of_offering(db: &mut PgConnection, offering: Uuid) -> Result<Vec<Pattern>> {
    Ok(sqlx::query_as(fixed(format!("{PATTERN} WHERE p.offering_id = $1 ORDER BY p.id"))).bind(offering).fetch_all(db).await?)
}

/// Saves a pattern and makes its first sessions. The caller holds the club's schedule.
/// `strict` refuses someone not qualified. Without it they are left off and the dates are listed.
pub async fn add(tx: &mut PgConnection, actor: &By, site: &Site, n: &NewPattern, strict: bool) -> Result<(Uuid, Vec<NaiveDate>, Vec<Gap>)> {
    sessions::may_write(tx, actor, site.id, n.activity_id, None).await?;
    let id = save(tx, site, n).await?;
    // Someone not qualified on the first day needs a reason now, and not a gap on every date.
    for a in &n.staff {
        let why = instructors::not_qualified(tx, a.instructor_id, n.activity_id, site.id, n.starts_on.max(time::today(site.zone))).await?;
        if let Some(why) = why.filter(|_| strict && super::optional(&a.reason).is_none()) {
            return Err(Error::invalid("reason", format!("{why} Give a reason to put them on it anyway.")));
        }
    }
    let (made, gaps) = extend(tx, actor, site, id).await?;
    Ok((id, made, gaps))
}

/// Saves a pattern without making anything.
pub async fn save(tx: &mut PgConnection, site: &Site, n: &NewPattern) -> Result<Uuid> {
    let days = weekdays(&n.weekdays)?;
    let at = time::read_clock("at_time", &n.at_time)?;
    if n.ends_on.is_some_and(|e| e < n.starts_on) {
        return Err(Error::invalid("ends_on", "This is before the first day."));
    }
    let weeks = n.weeks_ahead.unwrap_or(8);
    within("weeks_ahead", weeks, 1, 52)?;
    let usual: Option<(i32, i32)> = sqlx::query_as("SELECT minutes, capacity FROM bookings.activity_at WHERE id = $1 AND club_id = $2 AND offered")
        .bind(n.activity_id)
        .bind(site.id)
        .fetch_optional(&mut *tx)
        .await?;
    let (minutes, capacity) = usual.ok_or_else(|| Error::invalid("activity_id", format!("This is not offered at {}.", site.name)))?;
    let capacity = match n.offering_id {
        Some(o) => programs::places(tx, o, n.part_id, n.activity_id).await?,
        None => n.capacity.unwrap_or(capacity),
    };
    let minutes = n.minutes.unwrap_or(minutes);
    within("minutes", minutes, 5, 1440)?;
    within("capacity", capacity, 1, 10_000)?;
    minutes::allowed(n.setup_minutes, n.turnover_minutes)?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO bookings.pattern (id, activity_id, club_id, space_id, offering_id, part_id, weekdays, at_time, minutes, capacity, starts_on, ends_on, weeks_ahead, publishes,
           setup_minutes, turnover_minutes)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
    )
    .bind(id)
    .bind(n.activity_id)
    .bind(site.id)
    .bind(n.space_id)
    .bind(n.offering_id)
    .bind(n.part_id)
    .bind(&days)
    .bind(at)
    .bind(minutes)
    .bind(capacity)
    .bind(n.starts_on)
    .bind(n.ends_on)
    .bind(weeks)
    .bind(n.publishes)
    .bind(n.setup_minutes)
    .bind(n.turnover_minutes)
    .execute(&mut *tx)
    .await
    .said()?;
    set_staff(tx, id, &n.staff).await?;
    Ok(id)
}

pub async fn set_staff(tx: &mut PgConnection, pattern: Uuid, staff: &[Assign]) -> Result<()> {
    sqlx::query("UPDATE bookings.pattern_staff SET live = false WHERE pattern_id = $1").bind(pattern).execute(&mut *tx).await?;
    for a in staff {
        sqlx::query(
            "INSERT INTO bookings.pattern_staff (pattern_id, instructor_id, role, reason) VALUES ($1, $2, $3, $4)
             ON CONFLICT (pattern_id, instructor_id) DO UPDATE SET role = excluded.role, reason = excluded.reason, live = true",
        )
        .bind(pattern)
        .bind(a.instructor_id)
        .bind(if a.role.as_deref() == Some("assistant") { "assistant" } else { "lead" })
        .bind(super::optional(&a.reason))
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Makes every session the pattern still lacks, up to its weeks ahead. A date that cannot be filled is
/// noted with the reason and tried again the next day, so a room that comes free is not missed.
pub async fn extend(tx: &mut PgConnection, actor: &By, site: &Site, id: Uuid) -> Result<(Vec<NaiveDate>, Vec<Gap>)> {
    let p = one(tx, id).await?;
    if !p.makes {
        return Ok((Vec::new(), Vec::new()));
    }
    let today = time::today(site.zone);
    let last = today + Days::new(7 * p.weeks_ahead as u64);
    let last = p.ends_on.map_or(last, |e| e.min(last));
    let done: Vec<(NaiveDate,)> = sqlx::query_as("SELECT pattern_date FROM bookings.session WHERE pattern_id = $1").bind(id).fetch_all(&mut *tx).await?;
    let at: NaiveTime = time::read_clock("at_time", &p.at_time)?;
    let staff: Vec<Assign> = p.staff.iter().map(|t| Assign { instructor_id: t.instructor_id, role: Some(t.role.clone()), reason: t.reason.clone() }).collect();
    let (mut made, mut gaps) = (Vec::new(), Vec::new());
    for date in p.starts_on.max(today).iter_days().take_while(|d| *d <= last) {
        if !p.weekdays.contains(&time::weekday(date)) || done.contains(&(date,)) {
            continue;
        }
        let starts = time::moment(site.zone, date.and_time(at));
        if starts <= Utc::now() {
            continue;
        }
        let mut make = Make {
            space_id: p.space_id,
            minutes: Some(p.minutes),
            capacity: Some(p.capacity),
            setup_minutes: p.setup_minutes,
            turnover_minutes: p.turnover_minutes,
            staff: Vec::new(),
            pattern: Some((id, date)),
            offering_id: p.offering_id,
            part_id: p.part_id,
            publish: p.publishes,
            ..Make::new(p.activity_id, starts)
        };
        let ends = starts + chrono::Duration::minutes(p.minutes.into());
        let mut without = None;
        // The session matters more than who was meant to teach it. It is made, and shows up as needing someone.
        // Whoever is away stays on it, so that it is theirs again when they come back sooner.
        for a in &staff {
            let busy = sessions::instructor_busy(tx, site, a.instructor_id, (starts, ends), Uuid::nil(), true).await?;
            let unfit = match &a.reason {
                Some(_) => None,
                None => instructors::not_qualified(tx, a.instructor_id, p.activity_id, site.id, date).await?,
            };
            match busy.or(unfit) {
                Some(why) => without = Some(why),
                None => make.staff.push(a.clone()),
            }
        }
        let why = match sessions::make(tx, actor, site, &make).await {
            Ok(_) => {
                made.push(date);
                without
            }
            // Refused by a check made before anything was written, so the rest can go on.
            Err(Error::Told(problem)) if problem.status == 409 || problem.status == 422 => Some(problem.detail),
            Err(e) => return Err(e),
        };
        if let Some(why) = why {
            sqlx::query("INSERT INTO bookings.pattern_gap (pattern_id, on_date, why) VALUES ($1, $2, $3) ON CONFLICT (pattern_id, on_date) DO UPDATE SET why = excluded.why")
                .bind(id)
                .bind(date)
                .bind(&why)
                .execute(&mut *tx)
                .await?;
            gaps.push(Gap { on_date: date, why });
        }
    }
    sqlx::query("UPDATE bookings.pattern SET made_through = $2 WHERE id = $1").bind(id).bind(last).execute(&mut *tx).await?;
    if !made.is_empty() {
        event(tx, actor, "pattern.extended", ("pattern", id), p.version, json!({ "club_id": site.id, "sessions": made.len(), "through": last })).await?;
    }
    Ok((made, gaps))
}

/// Keeps every pattern the asked number of weeks ahead. The one waiting longest goes first.
pub async fn extend_all(app: &App, deadline: Option<Instant>) -> Result<bool> {
    let actor = By::harbor();
    let all: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, club_id FROM bookings.pattern WHERE makes AND (ends_on IS NULL OR (ends_on >= platform.today(club_id) AND made_through IS DISTINCT FROM ends_on)
           OR EXISTS (SELECT 1 FROM bookings.pattern_gap g WHERE g.pattern_id = pattern.id AND g.on_date >= platform.today(pattern.club_id)))
         ORDER BY made_through NULLS FIRST, id",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, club) in all {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
        let mut tx = app.pool.begin().await?;
        lock_schedule(&mut tx, club).await?;
        let staff: Vec<(Uuid,)> =
            sqlx::query_as("SELECT instructor_id FROM bookings.pattern_staff WHERE pattern_id = $1 AND live").bind(id).fetch_all(&mut *tx).await?;
        lock_instructors(&mut tx, &staff.into_iter().map(|s| s.0).collect::<Vec<_>>()).await?;
        let site = site(&mut tx, club).await?;
        match extend(&mut tx, &actor, &site, id).await {
            Ok(_) => tx.commit().await?,
            // One pattern that fails must not stop the others.
            Err(e) => tracing::error!(pattern = %id, error = %e, "a weekly pattern could not be extended"),
        }
    }
    Ok(true)
}

/// Add a weekly pattern and its first sessions. With `dry_run` nothing is saved.
#[utoipa::path(post, path = "/v1/schedule/patterns", operation_id = "addPattern", tag = "Schedule", request_body = NewPattern,
    responses((status = 200, description = "What it would do", body = PatternResult), (status = 201, body = PatternResult), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, mut headers: HeaderMap, body: Sent<NewPattern>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    caller.need_at("schedule.write", body.club_id)?;
    if body.dry_run {
        headers.remove("idempotency-key");
    }
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/schedule/patterns");
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    lock_schedule(tx, body.club_id).await?;
    lock_instructors(tx, &body.staff.iter().map(|a| a.instructor_id).collect::<Vec<_>>()).await?;
    let site = site(tx, body.club_id).await?;
    let (id, made, gaps) = add(tx, &actor, &site, &body, true).await?;
    if body.dry_run {
        return Answer::new(StatusCode::OK, 0, &PatternResult { made, gaps, ..Default::default() });
    }
    let pattern = one(tx, id).await?;
    let about = json!({ "name": pattern.name, "weekdays": pattern.weekdays, "at_time": pattern.at_time, "sessions": made.len() });
    audit(tx, &actor, "pattern.added", ("pattern", id), None, None, Some(about)).await?;
    event(tx, &actor, "pattern.created", ("pattern", id), 1, json!({ "club_id": site.id })).await?;
    let answer = Answer::new(StatusCode::CREATED, pattern.version, &PatternResult { pattern: Some(pattern), made, gaps, ..Default::default() })?;
    change.finish(&app, answer).await
}

/// Only the fields you send are changed, for sessions from a day on.
#[derive(Serialize, Deserialize, ToSchema, Clone)]
pub struct PatternChange {
    /// The first day the change is for. Sessions changed on their own are left as they are.
    pub from: NaiveDate,
    pub space_id: Option<String>,
    pub weekdays: Option<Vec<i32>>,
    pub at_time: Option<String>,
    pub minutes: Option<i32>,
    pub capacity: Option<i32>,
    pub weeks_ahead: Option<i32>,
    /// Minutes to keep the room free before each of them. In another room they take what that room asks for when this is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_minutes: Option<i32>,
    /// The same after each of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turnover_minutes: Option<i32>,
    pub publishes: Option<bool>,
    pub staff: Option<Vec<Assign>>,
    /// Tell the coaches: who is new on it, who it is taken from, and who teaches it on new days, at a new time or in a new room. Each of them gets one message
    /// about all its sessions. Nobody is told when it is left out.
    pub tell_coaches: Option<bool>,
    #[serde(default)]
    pub dry_run: bool,
}

async fn held(tx: &mut PgConnection, caller: &Caller, id: Uuid, staff: Option<&[Assign]>) -> Result<(Site, Pattern)> {
    let (club, activity): (Uuid, Uuid) = sqlx::query_as("SELECT club_id, activity_id FROM bookings.pattern WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::not_found("pattern"))?;
    caller.need_of("schedule.write", club, "pattern")?;
    lock_schedule(tx, club).await?;
    sessions::may_write(tx, &By::of(caller), club, activity, Some(id)).await?;
    let p = one(tx, id).await?;
    let ids: Vec<Uuid> = p.staff.iter().map(|s| s.instructor_id).chain(staff.into_iter().flatten().map(|a| a.instructor_id)).collect();
    lock_instructors(tx, &ids).await?;
    Ok((site(tx, club).await?, p))
}

/// Change a pattern and the sessions it made from a day on. Needs `If-Match`. Everyone booked is told. Nothing changes if any session cannot move.
#[utoipa::path(patch, path = "/v1/schedule/patterns/{id}", operation_id = "changePattern", tag = "Schedule", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = PatternChange,
    responses((status = 200, body = PatternResult), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn update(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, mut headers: HeaderMap, body: Sent<PatternChange>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    if body.dry_run {
        headers.remove("idempotency-key");
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PATCH /v1/schedule/patterns/{id} {expected}"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let (site, before) = held(tx, &caller, id, body.staff.as_deref()).await?;
    if before.version != expected {
        return Err(Error::stale());
    }
    let days = body.weekdays.as_deref().map_or(Ok(before.weekdays.clone()), weekdays)?;
    let at_time = body.at_time.clone().unwrap_or(before.at_time.clone());
    let at = time::read_clock("at_time", &at_time)?;
    let minutes = body.minutes.unwrap_or(before.minutes);
    within("minutes", minutes, 5, 1440)?;
    let capacity = body.capacity.unwrap_or(before.capacity);
    within("capacity", capacity, 1, 10_000)?;
    if before.offering_id.is_some() && capacity != before.capacity {
        return Err(Error::invalid("capacity", "The places belong to the program. Change them there."));
    }
    let weeks = body.weeks_ahead.unwrap_or(before.weeks_ahead);
    within("weeks_ahead", weeks, 1, 52)?;
    let space = changed_id("space_id", &body.space_id, before.space_id)?;
    minutes::allowed(body.setup_minutes, body.turnover_minutes)?;
    let usual = minutes::usual(tx, site.id, before.activity_id, space).await?;
    // What is the same as usual follows the room from now on.
    let chosen = |sent: Option<i32>, usual: i32, had: Option<i32>| match sent {
        Some(n) => (n != usual).then_some(n),
        None => had.filter(|_| space == before.space_id),
    };
    sqlx::query(
        "UPDATE bookings.pattern SET space_id = $2, weekdays = $3, at_time = $4, minutes = $5, capacity = $6, weeks_ahead = $7, publishes = $8, setup_minutes = $9, turnover_minutes = $10,
           version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(space)
    .bind(&days)
    .bind(at)
    .bind(minutes)
    .bind(capacity)
    .bind(weeks)
    .bind(body.publishes.unwrap_or(before.publishes))
    .bind(chosen(body.setup_minutes, usual.setup, before.setup_minutes))
    .bind(chosen(body.turnover_minutes, usual.turnover, before.turnover_minutes))
    .execute(&mut **tx)
    .await
    .said()?;
    if let Some(staff) = &body.staff {
        set_staff(tx, id, staff).await?;
    }
    let from = body.from.max(time::today(site.zone));
    let actor = actor.at_once(Uuid::now_v7());
    let part_of = (body.tell_coaches == Some(true)).then(Uuid::now_v7);
    let heard = part_of.map(|set| Heard { part_of: Some(set) });
    let mut out = PatternResult::default();
    for (session, date) in upcoming(tx, id, from).await? {
        let s = sessions::held(tx, &actor, session).await?;
        if !days.contains(&time::weekday(date)) {
            sessions::call_off(tx, &actor, &s, "The weekly schedule changed.", heard).await?;
            out.cancelled += 1;
            out.booked += i64::from(s.taken + s.waiting);
            continue;
        }
        let c = SessionChange {
            starts_local: Some(date.and_time(at).format("%Y-%m-%dT%H:%M").to_string()),
            minutes: Some(minutes),
            space_id: body.space_id.clone(),
            capacity: body.capacity.is_some().then_some(capacity),
            setup_minutes: body.setup_minutes,
            turnover_minutes: body.turnover_minutes,
            staff: body.staff.clone(),
            tell_coaches: body.tell_coaches,
            part_of,
            ..Default::default()
        };
        // Said with its date, so it is clear which week is in the way.
        sessions::alter(tx, &actor, &site, &s, &c, false).await?;
        out.changed += 1;
        out.booked += i64::from(s.taken + s.waiting);
    }
    (out.made, out.gaps) = extend(tx, &actor, &site, id).await?;
    if body.dry_run {
        return Answer::new(StatusCode::OK, before.version, &out);
    }
    let after = one(tx, id).await?;
    bookings::tell_together(tx, &actor, true).await?;
    if let Some(part_of) = part_of {
        tell_coaches(tx, &actor, &before, &after, &out, from, part_of).await?;
    }
    let (old, new) = super::differences(&before, &after)?;
    audit(tx, &actor, "pattern.changed", ("pattern", id), None, Some(old), Some(new)).await?;
    event(tx, &actor, "pattern.updated", ("pattern", id), after.version, json!({ "club_id": site.id, "from": from })).await?;
    let version = after.version;
    out.pattern = Some(after);
    let answer = Answer::new(StatusCode::OK, version, &out)?;
    change.finish(&app, answer).await
}

/// Ends the set of a change to a whole pattern. On another day of the week its sessions are new ones. Whoever is new on it hears of those as well,
/// and whoever stays on it hears of all that there are now.
async fn tell_coaches(tx: &mut PgConnection, actor: &By, before: &Pattern, after: &Pattern, out: &PatternResult, from: NaiveDate, part_of: Uuid) -> Result<()> {
    let on = |p: &Pattern, who: Uuid| p.staff.iter().any(|t| t.instructor_id == who);
    let made: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM bookings.session WHERE pattern_id = $1 AND pattern_date = ANY($2) ORDER BY id")
        .bind(after.id)
        .bind(&out.made)
        .fetch_all(&mut *tx)
        .await?;
    for id in made {
        let s = sessions::one(tx, id).await?;
        let staff: Vec<Assign> = s.staff.iter().map(|t| Assign { instructor_id: t.instructor_id, role: Some(t.role.clone()), reason: None }).collect();
        let new = staff.iter().filter(|a| !on(before, a.instructor_id)).collect();
        sessions::say_who_teaches(tx, actor, &s, new, &[], None, Some(part_of)).await?;
    }
    let place = |p: &Pattern| (p.weekdays.clone(), p.at_time.clone(), p.minutes, p.space_id);
    let moved: Vec<Uuid> = after.staff.iter().map(|t| t.instructor_id).filter(|w| place(before) != place(after) && on(before, *w)).collect();
    let count = out.changed + out.cancelled + out.made.len() as i64;
    end_set(tx, actor, after, part_of, json!({ "from": from, "moved": moved, "count": count })).await
}

/// The last event of a change to a whole pattern. Coaches are told from this one.
async fn end_set(tx: &mut PgConnection, actor: &By, p: &Pattern, part_of: Uuid, mut data: Value) -> Result<()> {
    if data["count"] == 0 {
        return Ok(());
    }
    data["part_of"] = json!(part_of);
    data["pattern_id"] = json!(p.id);
    event(tx, actor, "cover.settled", ("settling", part_of), 1, data).await
}

/// Sessions of a pattern still to come from a day on, that nobody changed on their own.
async fn upcoming(tx: &mut PgConnection, id: Uuid, from: NaiveDate) -> Result<Vec<(Uuid, NaiveDate)>> {
    Ok(sqlx::query_as(
        "SELECT id, pattern_date FROM bookings.session WHERE pattern_id = $1 AND pattern_date >= $2 AND state <> 'cancelled' AND NOT by_hand AND starts_at > now() ORDER BY id",
    )
    .bind(id)
    .bind(from)
    .fetch_all(tx)
    .await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PatternEnd {
    /// The last day it runs.
    pub last_day: NaiveDate,
    /// Told to everyone booked after it.
    pub reason: String,
    /// Tell each coach in one message which sessions are cancelled. The reason is not in it. Nobody is told when it is left out.
    pub tell_coaches: Option<bool>,
    #[serde(default)]
    pub dry_run: bool,
}

/// End a pattern. Its sessions after the last day are cancelled.
#[utoipa::path(post, path = "/v1/schedule/patterns/{id}/end", operation_id = "endPattern", tag = "Schedule", params(("id" = Uuid, Path)), request_body = PatternEnd,
    responses((status = 200, body = PatternResult), (status = 422, body = Problem)))]
pub async fn end(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, mut headers: HeaderMap, body: Sent<PatternEnd>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    let reason = filled("reason", &body.reason)?;
    if body.dry_run {
        headers.remove("idempotency-key");
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/schedule/patterns/{id}/end"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let (site, before) = held(tx, &caller, id, None).await?;
    if body.last_day < before.starts_on {
        return Err(Error::invalid("last_day", "This is before the pattern began."));
    }
    sqlx::query("UPDATE bookings.pattern SET ends_on = $2, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(body.last_day)
        .execute(&mut **tx)
        .await?;
    let actor = actor.at_once(Uuid::now_v7());
    let part_of = (body.tell_coaches == Some(true)).then(Uuid::now_v7);
    let mut out = PatternResult::default();
    for (session, _) in upcoming(tx, id, body.last_day + Days::new(1)).await? {
        let s = sessions::held(tx, &actor, session).await?;
        sessions::call_off(tx, &actor, &s, &reason, part_of.map(|set| Heard { part_of: Some(set) })).await?;
        out.cancelled += 1;
        out.booked += i64::from(s.taken + s.waiting);
    }
    if body.dry_run {
        return Answer::new(StatusCode::OK, before.version, &out);
    }
    let after = one(tx, id).await?;
    bookings::tell_together(tx, &actor, true).await?;
    if let Some(part_of) = part_of {
        end_set(tx, &actor, &after, part_of, json!({ "count": out.cancelled })).await?;
    }
    let about = json!({ "name": after.name, "last_day": body.last_day, "reason": reason, "cancelled": out.cancelled });
    audit(tx, &actor, "pattern.ended", ("pattern", id), None, None, Some(about)).await?;
    event(tx, &actor, "pattern.ended", ("pattern", id), after.version, json!({ "club_id": site.id, "last_day": body.last_day })).await?;
    let version = after.version;
    out.pattern = Some(after);
    let answer = Answer::new(StatusCode::OK, version, &out)?;
    change.finish(&app, answer).await
}
