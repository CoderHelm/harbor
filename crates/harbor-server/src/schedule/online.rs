//! Courts, lanes and fields that members book by themselves. The time is kept by an ordinary hold, so the rule about one use is
//! the same for everybody. A member hears that a time is not free and never why.
//!
//! Order of locks: the person, then the club's schedule. So the limits hold for somebody who presses twice.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::minutes::{Asked, MOST, Stay};
use super::{By, Site, begin, event, filled, holds, lock_schedule, rules, sessions, site, time, within};
use crate::access::blocked;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit};
use crate::db::fixed;
use crate::developer::open;
use crate::error::{Error, Problem, Result, Sent};

/// The kind of hold that keeps the time. Nobody else can choose it.
pub const KIND: &str = "member";
/// What the hold is called wherever a name may not be read.
const TITLE: &str = "Reserved";
const TAKEN: &str = "That time has just been taken. Choose another.";

/// How members may book one space.
#[derive(Clone, Debug, Serialize, Deserialize, FromRow, ToSchema)]
pub struct Online {
    /// Whether members may book it at all.
    pub members: bool,
    /// From and until what time of day, in minutes of the club's clock. 480 is 08:00.
    pub from_minute: i32,
    pub until_minute: i32,
    /// A booking can begin every so many minutes: 5, 10, 15, 20, 30 or 60.
    pub every_minutes: i32,
    /// How long a booking can be, in minutes.
    pub lengths: Vec<i32>,
    /// How many days ahead it can be booked.
    pub days_ahead: i32,
    /// How many bookings one person can have ahead of them at this club.
    pub most_ahead: i32,
    /// How many bookings one person can have on one day at this club.
    pub most_a_day: i32,
    /// Until how many minutes before the start a member can cancel.
    pub cancel_minutes: i32,
}

impl Online {
    fn checked(mut self) -> Result<Self> {
        within("from_minute", self.from_minute, 0, 1439)?;
        within("until_minute", self.until_minute, 1, 1440)?;
        if self.from_minute >= self.until_minute {
            return Err(Error::invalid("until_minute", "Choose a time after the first one."));
        }
        if ![5, 10, 15, 20, 30, 60].contains(&self.every_minutes) {
            return Err(Error::invalid("every_minutes", "Choose 5, 10, 15, 20, 30 or 60 minutes."));
        }
        self.lengths.sort_unstable();
        self.lengths.dedup();
        if self.lengths.is_empty() || self.lengths.len() > 8 {
            return Err(Error::invalid("lengths", "Choose 1 to 8 lengths."));
        }
        for n in &self.lengths {
            within("lengths", *n, 5, 1440)?;
        }
        if self.lengths[0] > self.until_minute - self.from_minute {
            return Err(Error::invalid("lengths", "The shortest booking does not fit between these times."));
        }
        within("days_ahead", self.days_ahead, 0, 365)?;
        within("most_ahead", self.most_ahead, 1, 100)?;
        within("most_a_day", self.most_a_day, 1, 24)?;
        within("cancel_minutes", self.cancel_minutes, 0, 20_160)?;
        Ok(self)
    }
}

#[derive(FromRow)]
struct Open {
    id: Uuid,
    name: String,
    kind: String,
    setup_minutes: i32,
    clearing_minutes: i32,
    #[sqlx(flatten)]
    online: Online,
}

const OPEN: &str = "SELECT s.id, s.name, k.name AS kind, s.setup_minutes, s.clearing_minutes, o.members, o.from_minute, o.until_minute, o.every_minutes, o.lengths, o.days_ahead, o.most_ahead, o.most_a_day, o.cancel_minutes
   FROM spaces.online o JOIN bookings.space s ON s.id = o.space_id JOIN bookings.space_kind k ON k.code = s.kind WHERE o.members AND s.state = 'open'";

// ------------------------------------------------------------------ what is free

/// A time somebody can begin at, and how long they can stay.
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct FreeTime {
    pub starts_at: DateTime<Utc>,
    #[schema(example = "2030-01-31T18:00")]
    pub starts_local: String,
    /// In minutes. Only what fits before the next booking.
    pub lengths: Vec<i32>,
    /// Until when the member can cancel it. Null when that is over already.
    pub cancel_until: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
pub struct FreeSpace {
    pub id: Uuid,
    #[schema(example = "Half field A")]
    pub name: String,
    #[schema(example = "Field")]
    pub kind: String,
    /// The first day on which this day can be booked. Null when it can be already.
    pub opens_on: Option<NaiveDate>,
    pub times: Vec<FreeTime>,
}

/// The spaces members can book, with what is free on one day.
#[derive(Serialize, ToSchema)]
pub struct FreeDay {
    pub club_id: Uuid,
    pub time_zone: String,
    pub day: NaiveDate,
    /// The last day that can be booked now in any of them.
    pub last_day: Option<NaiveDate>,
    /// What keeps this person from booking on this day, in words.
    pub note: Option<String>,
    pub spaces: Vec<FreeSpace>,
}

type Span = (DateTime<Utc>, DateTime<Utc>);

/// The times of one day at which something still fits. `taken` is everything on in this space and in those that touch it, with the minutes around it.
/// `around` is how long the space is kept free before a booking and after it. A member sees none of it, only the times that are left.
fn free_times(site: &Site, o: &Online, (setup, clearing): (i32, i32), day: NaiveDate, taken: &[Span], now: DateTime<Utc>) -> Vec<FreeTime> {
    let midnight = day.and_hms_opt(0, 0, 0).unwrap_or_default();
    let ends_by = time::moment(site.zone, midnight + Duration::minutes(o.until_minute.into()));
    let mut out = Vec::new();
    for minute in (o.from_minute..o.until_minute).step_by(o.every_minutes.max(1) as usize) {
        let wanted = midnight + Duration::minutes(minute.into());
        let starts = time::moment(site.zone, wanted);
        // A time that the clock jumps over is not there on that day.
        if starts <= now || time::local(site.zone, starts) != wanted {
            continue;
        }
        let needed = starts - Duration::minutes(setup.into());
        let next =
            taken.iter().filter(|(_, to)| *to > needed).map(|(from, _)| *from - Duration::minutes(clearing.into())).min().unwrap_or(ends_by).min(ends_by);
        let lengths: Vec<i32> = o.lengths.iter().copied().filter(|n| starts + Duration::minutes((*n).into()) <= next).collect();
        if !lengths.is_empty() {
            let until = starts - Duration::minutes(o.cancel_minutes.into());
            out.push(FreeTime { starts_at: starts, starts_local: time::write(site.zone, starts), lengths, cancel_until: (until > now).then_some(until) });
        }
    }
    out
}

/// What is free at a club on one day, and whether this person can book then. Without a day only the spaces, which is quick.
pub async fn free_day(db: &mut PgConnection, club: Uuid, on: Option<NaiveDate>, person: Uuid) -> Result<FreeDay> {
    let site = site(db, club).await?;
    let open: Vec<Open> =
        sqlx::query_as(fixed(format!("{OPEN} AND s.club_id = $1 ORDER BY k.name, lower(s.name), s.id"))).bind(club).fetch_all(&mut *db).await?;
    let (today, now) = (time::today(site.zone), Utc::now());
    let day = on.unwrap_or(today);
    let last_day = open.iter().map(|s| s.online.days_ahead).max().and_then(|n| today.checked_add_days(Days::new(n as u64)));
    if on.is_none() || open.is_empty() {
        let spaces = open.into_iter().map(|s| FreeSpace { id: s.id, name: s.name, kind: s.kind, opens_on: None, times: vec![] }).collect();
        return Ok(FreeDay { club_id: club, time_zone: site.zone.name().into(), day, last_day, note: None, spaces });
    }
    let ids: Vec<Uuid> = open.iter().map(|s| s.id).collect();
    let (from, to) = time::span(site.zone, day, day);
    let rows: Vec<(Uuid, DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT s.id, lower(u.during), upper(u.during) FROM unnest($1::uuid[]) s (id) CROSS JOIN LATERAL spaces.touching(s.id) t (id)
         JOIN bookings.space_use u ON u.space_id = t.id AND u.live AND u.during && tstzrange($2, $3)",
    )
    .bind(&ids)
    .bind(from - Duration::minutes(MOST.into()))
    .bind(to + Duration::minutes(MOST.into()))
    .fetch_all(&mut *db)
    .await?;
    let mut taken: HashMap<Uuid, Vec<Span>> = HashMap::new();
    for (space, from, until) in rows {
        taken.entry(space).or_default().push((from, until));
    }
    let note = if day >= today { stopped(db, &site, person, day).await? } else { None };
    let spaces = open
        .into_iter()
        .map(|s| {
            let opens = day.checked_sub_days(Days::new(s.online.days_ahead as u64)).filter(|d| *d > today);
            let times = if opens.is_some() {
                vec![]
            } else {
                free_times(&site, &s.online, (s.setup_minutes, s.clearing_minutes), day, taken.get(&s.id).map_or(&[], Vec::as_slice), now)
            };
            FreeSpace { id: s.id, name: s.name, kind: s.kind, opens_on: opens, times }
        })
        .collect();
    Ok(FreeDay { club_id: club, time_zone: site.zone.name().into(), day, last_day, note, spaces })
}

/// What keeps somebody from booking anything that day, whatever the time. Without their name: it is read by themselves or a parent.
async fn stopped(db: &mut PgConnection, site: &Site, person: Uuid, day: NaiveDate) -> Result<Option<String>> {
    let status: String = sqlx::query_scalar("SELECT status FROM people.person WHERE id = $1").bind(person).fetch_one(&mut *db).await?;
    if status != "active" || !blocked(db, site.id, &[person], "book", day).await?.is_empty() {
        return Ok(Some("Booking is not possible here at the moment. Please see the front desk.".into()));
    }
    if !rules::Holds::read(db, person, site.id).await?.member_on(day) {
        return Ok(Some("Booking is for members, and no membership is active on this day.".into()));
    }
    Ok(None)
}

// ------------------------------------------------------------------ bookings

/// A space somebody booked for a time.
#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct SpaceBooking {
    pub id: Uuid,
    /// Who it is for.
    pub person_id: Uuid,
    pub space_id: Uuid,
    #[schema(example = "Half field A")]
    pub space: String,
    pub club_id: Uuid,
    pub time_zone: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    #[schema(example = "2030-01-31T18:00")]
    pub starts_local: String,
    pub minutes: i32,
    /// `booked`, `past`, `cancelled` by the member or `cancelled_by_club`.
    pub state: String,
    pub cancel_until: DateTime<Utc>,
    pub cancel_until_local: String,
    pub can_cancel: bool,
    /// Why the club cancelled it, when it said so.
    pub reason: Option<String>,
}

const BOOKING: &str = "SELECT b.id, b.person_id, h.space_id, s.name AS space, s.club_id, c.time_zone, h.starts_at, h.ends_at,
     to_char(h.starts_at AT TIME ZONE c.time_zone, 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local, (extract(epoch FROM h.ends_at - h.starts_at) / 60)::int AS minutes,
     CASE WHEN b.ended_by = 'club' THEN 'cancelled_by_club' WHEN b.ended_by = 'member' THEN 'cancelled' WHEN h.ends_at <= now() THEN 'past' ELSE 'booked' END AS state,
     b.cancel_until, to_char(b.cancel_until AT TIME ZONE c.time_zone, 'YYYY-MM-DD\"T\"HH24:MI') AS cancel_until_local, b.ended_at IS NULL AND b.cancel_until > now() AS can_cancel,
     CASE WHEN b.ended_by = 'club' THEN b.reason END AS reason
   FROM spaces.booking b JOIN bookings.space_hold h ON h.id = b.hold_id JOIN bookings.space s ON s.id = h.space_id JOIN platform.club c ON c.id = s.club_id";

pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<SpaceBooking> {
    sqlx::query_as(fixed(format!("{BOOKING} WHERE b.id = $1"))).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("booking"))
}

/// The bookings of these people. What the club cancelled stays with those ahead until its time is over, so nobody comes for nothing.
pub async fn of(db: &mut PgConnection, people: &[Uuid], past: bool, limit: i64) -> Result<Vec<SpaceBooking>> {
    let which =
        if past { "h.ends_at <= now() ORDER BY h.starts_at DESC" } else { "h.ends_at > now() AND b.ended_by IS DISTINCT FROM 'member' ORDER BY h.starts_at" };
    Ok(sqlx::query_as(fixed(format!("{BOOKING} WHERE b.person_id = ANY($1) AND {which}, b.id LIMIT $2"))).bind(people).bind(limit).fetch_all(db).await?)
}

/// The booking that a hold is there for, while it stands.
pub async fn of_hold(db: &mut PgConnection, hold: Uuid) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar("SELECT id FROM spaces.booking WHERE hold_id = $1 AND ended_at IS NULL").bind(hold).fetch_optional(db).await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewSpaceBooking {
    pub space_id: Uuid,
    #[schema(example = "2030-01-31T18:00")]
    pub starts_local: String,
    pub minutes: i32,
    /// Who it is for. Leave out for the member. Otherwise a child they may book for.
    pub person_id: Option<Uuid>,
}

/// The club of a space that members can book. To a member every other space is not there.
pub async fn club_of(db: &mut PgConnection, space: Uuid) -> Result<Uuid> {
    sqlx::query_scalar(
        "SELECT s.club_id FROM spaces.online o JOIN bookings.space s ON s.id = o.space_id WHERE o.space_id = $1 AND o.members AND s.state = 'open'",
    )
    .bind(space)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::not_found("space"))
}

/// Books a space for a member. Who may act for whom is settled before.
pub async fn book(tx: &mut PgConnection, by: &By, me: Uuid, person: Uuid, body: &NewSpaceBooking) -> Result<SpaceBooking> {
    // Not as strong as a lock for a change of the record, so nobody who only mentions the person waits for it.
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR NO KEY UPDATE").bind(person).execute(&mut *tx).await?;
    let club = club_of(tx, body.space_id).await?;
    lock_schedule(tx, club).await?;
    // Read again: the settings are changed under the same lock.
    let space: Open =
        sqlx::query_as(fixed(format!("{OPEN} AND s.id = $1"))).bind(body.space_id).fetch_optional(&mut *tx).await?.ok_or_else(|| Error::not_found("space"))?;
    let (site, o) = (site(tx, club).await?, &space.online);
    let wanted = time::read("starts_local", &body.starts_local)?;
    let (starts, now, day) = (time::moment(site.zone, wanted), Utc::now(), wanted.date());
    let ends = starts + Duration::minutes(body.minutes.into());
    if starts <= now {
        return Err(Error::invalid("starts_local", "This time has passed. Choose another."));
    }
    if let Some(opens) = day.checked_sub_days(Days::new(o.days_ahead as u64)).filter(|d| *d > time::today(site.zone)) {
        return Err(Error::invalid("starts_local", format!("This day can be booked from {}.", opens.format("%B %-d"))));
    }
    if !o.lengths.contains(&body.minutes) {
        return Err(Error::invalid("minutes", "Choose one of the lengths shown."));
    }
    if !free_times(&site, o, (0, 0), day, &[], now).iter().any(|t| t.starts_local == time::write(site.zone, starts) && t.lengths.contains(&body.minutes)) {
        return Err(Error::invalid("starts_local", "Choose one of the times shown."));
    }
    if let Some(why) = stopped(tx, &site, person, day).await? {
        return Err(Error::conflict(why));
    }
    let holds = rules::Holds::read(tx, person, club).await?;
    let (plan, closed) = holds.plan(Some("classes"), day, starts);
    if plan.is_none() {
        return Err(Error::conflict(match closed {
            Some(why) => format!("{why} Choose another time."),
            None => "Your membership does not open this club. Please see the front desk.".into(),
        }));
    }
    let (from, to) = time::span(site.zone, day, day);
    let (ahead, that_day): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE h.starts_at > now()), count(*) FILTER (WHERE h.starts_at >= $3 AND h.starts_at < $4)
         FROM spaces.booking b JOIN bookings.space_hold h ON h.id = b.hold_id JOIN bookings.space s ON s.id = h.space_id
         WHERE b.person_id = $1 AND s.club_id = $2 AND b.ended_at IS NULL",
    )
    .bind(person)
    .bind(club)
    .bind(from)
    .bind(to)
    .fetch_one(&mut *tx)
    .await?;
    let many = |n: i64| if n == 1 { "1 booking".to_string() } else { format!("{n} bookings") };
    if that_day >= o.most_a_day.into() {
        return Err(Error::conflict(format!("You have {} on this day, which is the most here. Choose another day.", many(that_day))));
    }
    if ahead >= o.most_ahead.into() {
        return Err(Error::conflict(format!("You have {} ahead, which is the most here. Cancel one to book this.", many(ahead))));
    }
    // Asked here so that the refusal names nothing. The rule in the database has the last word.
    let stay = Stay { starts, ends, setup: space.setup_minutes, turnover: space.clearing_minutes };
    if sessions::space_taken(tx, &site, space.id, stay, Uuid::nil()).await?.is_some() {
        return Err(Error::conflict(TAKEN));
    }
    let hold = holds::hold(tx, by, &site, space.id, KIND, TITLE, Asked::usual(starts, ends)).await?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO spaces.booking (id, hold_id, person_id, booked_by_id, cancel_until) VALUES ($1, $2, $3, $4, $5)")
        .bind(id)
        .bind(hold)
        .bind(person)
        .bind(me)
        .bind(starts - Duration::minutes(o.cancel_minutes.into()))
        .execute(&mut *tx)
        .await?;
    let made = one(tx, id).await?;
    let about = json!({ "space": made.space, "starts_local": made.starts_local, "minutes": made.minutes });
    audit(tx, by, "space_booking.made", ("space_booking", id), Some(person), None, Some(about)).await?;
    event(tx, by, "space.held", ("space", space.id), 1, json!({ "club_id": club, "hold_id": hold })).await?;
    event(tx, by, "space_booking.made", ("space_booking", id), 1, json!({ "club_id": club, "person_id": person })).await?;
    Ok(made)
}

/// Holds one booking and its club's schedule. The person is not needed: less is never too much.
async fn held(tx: &mut PgConnection, id: Uuid) -> Result<(SpaceBooking, Uuid)> {
    let club = one(tx, id).await?.club_id;
    lock_schedule(tx, club).await?;
    let hold: Uuid = sqlx::query_scalar("SELECT hold_id FROM spaces.booking WHERE id = $1 FOR UPDATE").bind(id).fetch_one(&mut *tx).await?;
    Ok((one(tx, id).await?, hold))
}

async fn end(tx: &mut PgConnection, by: &By, (b, hold): (&SpaceBooking, Uuid), who: &str, reason: Option<&str>) -> Result<SpaceBooking> {
    sqlx::query("UPDATE spaces.booking SET ended_at = now(), ended_by = $2, reason = $3 WHERE id = $1")
        .bind(b.id)
        .bind(who)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
    holds::free(tx, by, (hold, b.space_id, b.club_id)).await?;
    let about = json!({ "space": b.space, "starts_local": b.starts_local, "by": who, "reason": reason });
    audit(tx, by, "space_booking.cancelled", ("space_booking", b.id), Some(b.person_id), Some(about), None).await?;
    event(tx, by, "space_booking.cancelled", ("space_booking", b.id), 2, json!({ "club_id": b.club_id, "person_id": b.person_id, "by": who })).await?;
    one(tx, b.id).await
}

/// The member gives it back.
pub async fn cancel(tx: &mut PgConnection, by: &By, id: Uuid) -> Result<SpaceBooking> {
    let (b, hold) = held(tx, id).await?;
    match b.state.as_str() {
        "booked" if b.can_cancel => end(tx, by, (&b, hold), "member", None).await,
        "booked" => Err(Error::conflict("It is too late to cancel this here. Please see the front desk.")),
        "past" => Err(Error::conflict("This booking is over.")),
        _ => Err(Error::conflict("This booking was cancelled already.")),
    }
}

/// The club takes it away, at any time before it is over. The member is told.
pub async fn call_off(tx: &mut PgConnection, by: &By, id: Uuid, reason: Option<&str>) -> Result<SpaceBooking> {
    let (b, hold) = held(tx, id).await?;
    match b.state.as_str() {
        "booked" => end(tx, by, (&b, hold), "club", reason).await,
        "past" => Err(Error::conflict("This booking is over.")),
        _ => Err(Error::conflict("This booking was cancelled already.")),
    }
}

// ------------------------------------------------------------------ for staff

/// How members may book a space, and how many bookings of theirs are ahead.
#[derive(Serialize, ToSchema)]
pub struct SpaceOnline {
    pub space_id: Uuid,
    /// Null until it is set for the first time. Then nobody but staff books it.
    pub online: Option<Online>,
    /// Bookings by members that have not begun. They stay as they are when this is changed or switched off.
    pub ahead: i64,
}

async fn settings(db: &mut PgConnection, space: Uuid) -> Result<SpaceOnline> {
    let online = sqlx::query_as(
        "SELECT members, from_minute, until_minute, every_minutes, lengths, days_ahead, most_ahead, most_a_day, cancel_minutes FROM spaces.online WHERE space_id = $1",
    )
    .bind(space)
    .fetch_optional(&mut *db)
    .await?;
    let ahead = sqlx::query_scalar(
        "SELECT count(*) FROM spaces.booking b JOIN bookings.space_hold h ON h.id = b.hold_id WHERE h.space_id = $1 AND b.ended_at IS NULL AND h.starts_at > now()",
    )
    .bind(space)
    .fetch_one(db)
    .await?;
    Ok(SpaceOnline { space_id: space, online, ahead })
}

/// Where members cannot come in, nobody can say how they book.
fn offered(app: &App) -> Result<()> {
    if open::to_members(app) { Ok(()) } else { Err(Error::not_found("page")) }
}

/// How members may book a space.
#[utoipa::path(get, path = "/v1/spaces/{id}/online", operation_id = "readSpaceOnline", tag = "Schedule", params(("id" = Uuid, Path)),
    responses((status = 200, body = SpaceOnline), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<SpaceOnline>> {
    caller.need_any(&["schedule.read"])?;
    offered(&app)?;
    let mut db = app.pool.acquire().await?;
    caller.need_of("schedule.read", super::setup::space(&mut db, id).await?.club_id, "space")?;
    Ok(Json(settings(&mut db, id).await?))
}

/// Say whether and how members may book a space. What is booked already stays as it is.
#[utoipa::path(put, path = "/v1/spaces/{id}/online", operation_id = "changeSpaceOnline", tag = "Schedule", params(("id" = Uuid, Path)), request_body = Online,
    responses((status = 200, body = SpaceOnline), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Online>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    offered(&app)?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PUT /v1/spaces/{id}/online"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let space = super::setup::space(tx, id).await?;
    caller.need_of("schedule.write", space.club_id, "space")?;
    let body = body.checked()?;
    lock_schedule(tx, space.club_id).await?;
    let before = settings(tx, id).await?;
    sqlx::query(
        "INSERT INTO spaces.online (space_id, members, from_minute, until_minute, every_minutes, lengths, days_ahead, most_ahead, most_a_day, cancel_minutes)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (space_id) DO UPDATE SET members = excluded.members, from_minute = excluded.from_minute, until_minute = excluded.until_minute,
           every_minutes = excluded.every_minutes, lengths = excluded.lengths, days_ahead = excluded.days_ahead, most_ahead = excluded.most_ahead,
           most_a_day = excluded.most_a_day, cancel_minutes = excluded.cancel_minutes, updated_at = now()",
    )
    .bind(id)
    .bind(body.members)
    .bind(body.from_minute)
    .bind(body.until_minute)
    .bind(body.every_minutes)
    .bind(&body.lengths)
    .bind(body.days_ahead)
    .bind(body.most_ahead)
    .bind(body.most_a_day)
    .bind(body.cancel_minutes)
    .execute(&mut **tx)
    .await?;
    let after = settings(tx, id).await?;
    let (old, new) = (before.online.map(serde_json::to_value).transpose()?, serde_json::to_value(&after.online)?);
    audit(tx, &actor, "space.online_changed", ("space", id), None, old, Some(new)).await?;
    event(tx, &actor, "space.updated", ("space", id), space.version, json!({})).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &after)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct CallingOff {
    /// Told to the member.
    pub reason: String,
}

/// Cancel a member's booking of a space. They are told, with the reason.
#[utoipa::path(post, path = "/v1/space-bookings/{id}/cancel", operation_id = "cancelSpaceBooking", tag = "Schedule", params(("id" = Uuid, Path)), request_body = CallingOff,
    responses((status = 200, body = SpaceBooking), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn cancel_for_club(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<CallingOff>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(body) = body?;
    let reason = filled("reason", &body.reason)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/space-bookings/{id}/cancel"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    caller.need_of("bookings.write", one(tx, id).await?.club_id, "booking")?;
    let after = call_off(tx, &actor, id, Some(&reason)).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &after)?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(zone: &str) -> Site {
        Site { id: Uuid::nil(), name: "Harbour".into(), zone: time::zone(zone).unwrap(), currency: "USD".into() }
    }
    fn online() -> Online {
        Online {
            members: true,
            from_minute: 0,
            until_minute: 240,
            every_minutes: 30,
            lengths: vec![60, 90],
            days_ahead: 7,
            most_ahead: 2,
            most_a_day: 1,
            cancel_minutes: 120,
        }
    }
    fn on(day: &str, taken: &[(&str, &str)]) -> Vec<(String, Vec<i32>)> {
        with((0, 0), day, taken)
    }
    fn with(around: (i32, i32), day: &str, taken: &[(&str, &str)]) -> Vec<(String, Vec<i32>)> {
        let ny = site("America/New_York");
        let at = |t: &str| time::moment(ny.zone, time::read("t", &format!("{day}T{t}")).unwrap());
        let taken: Vec<Span> = taken.iter().map(|(a, b)| (at(a), at(b))).collect();
        let times = free_times(&ny, &online(), around, day.parse().unwrap(), &taken, "2030-01-01T00:00:00Z".parse().unwrap());
        times.into_iter().map(|t| (t.starts_local[11..].to_string(), t.lengths)).collect()
    }

    #[test]
    fn only_what_fits_before_the_next_one_is_offered() {
        let free = on("2030-06-10", &[("01:30", "02:30")]);
        let want = [("00:00", vec![60, 90]), ("00:30", vec![60]), ("02:30", vec![60, 90]), ("03:00", vec![60])];
        assert_eq!(free, want.map(|(t, n)| (t.to_string(), n)));
        assert!(on("2030-06-10", &[("00:00", "04:00")]).is_empty());
    }

    #[test]
    fn what_is_offered_leaves_room_to_set_up_and_to_clear() {
        let free = with((15, 30), "2030-06-10", &[("02:00", "02:30")]);
        // 60 minutes end at 01:00 or 01:30 and are cleared by 02:00. After it 02:30 is too soon to be set up.
        let want = [("00:00", vec![60, 90]), ("00:30", vec![60]), ("03:00", vec![60])];
        assert_eq!(free, want.map(|(t, n)| (t.to_string(), n)));
    }

    #[test]
    fn a_time_the_clock_jumps_over_is_not_offered() {
        // In New York 02:00 to 03:00 is not there on March 10.
        let free: Vec<String> = on("2030-03-10", &[]).into_iter().map(|t| t.0).collect();
        assert_eq!(free, ["00:00", "00:30", "01:00", "01:30", "03:00"]);
    }
}
