//! Classes that a club's current system still runs: reading them in, taking them over and giving them back.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::format::{HARBOR_SOURCE, WEEKDAYS};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use crate::db::fixed;
use crate::error::{Error, Result};
use crate::imports;
use crate::schedule::outside::{self, OutsideBooking, Ref};
use crate::schedule::patterns::NewPattern;
use crate::schedule::sessions::{Assign, Make};
use crate::schedule::{By, Site, lock_instructors, lock_schedule, site, time};

/// Whether a file of the import format holds classes, and what its rows are called in the schedule.
pub fn kind(file: &str) -> Option<&'static str> {
    Some(match file {
        "class_types" => "activity",
        "rooms" => "space",
        "coaches" => "instructor",
        "class_series" => "pattern",
        "class_sessions" => "session",
        "class_bookings" => "booking",
        _ => return None,
    })
}

/// Found or made once. After that only Harbor changes them, so that a page written here is never written over.
pub fn once(file: &str) -> bool {
    matches!(file, "class_types" | "rooms" | "coaches")
}

#[derive(Deserialize)]
struct ClassType {
    name: String,
    description: Option<String>,
    minutes: i32,
    capacity: i32,
}

#[derive(Deserialize)]
struct Room {
    club_id: Uuid,
    name: String,
    holds: Option<i32>,
}

#[derive(Deserialize)]
struct Coach {
    name: String,
}

#[derive(Deserialize)]
struct Series {
    class_type_id: Uuid,
    club_id: Uuid,
    weekdays: Vec<String>,
    at_time: String,
    minutes: Option<i32>,
    capacity: Option<i32>,
    room_id: Option<Uuid>,
    coach_id: Option<Uuid>,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
}

#[derive(Deserialize)]
struct Day {
    class_type_id: Uuid,
    club_id: Uuid,
    series_id: Option<Uuid>,
    series_date: Option<NaiveDate>,
    starts_at: DateTime<Utc>,
    minutes: Option<i32>,
    capacity: Option<i32>,
    room_id: Option<Uuid>,
    coach_id: Option<Uuid>,
    state: Option<String>,
    cancel_reason: Option<String>,
}

#[derive(Deserialize)]
struct Booked {
    session_id: Uuid,
    person_id: Uuid,
    state: String,
    late: Option<bool>,
    booked_at: DateTime<Utc>,
}

/// Holds the schedules and coaches that a chunk of rows touches, always in the same order.
pub async fn hold(tx: &mut PgConnection, rows: &[&Value]) -> Result<HashMap<Uuid, Site>> {
    let ids = |column: &str| rows.iter().filter_map(|r| r.get(column)?.as_str()?.parse().ok()).collect::<BTreeSet<Uuid>>();
    let mut clubs = ids("club_id");
    let sessions: Vec<Uuid> = ids("session_id").into_iter().collect();
    clubs.extend(sqlx::query_scalar::<_, Uuid>("SELECT DISTINCT club_id FROM bookings.session WHERE id = ANY($1)").bind(sessions).fetch_all(&mut *tx).await?);
    let mut out = HashMap::new();
    for club in clubs {
        lock_schedule(tx, club).await?;
        out.insert(club, site(tx, club).await?);
    }
    lock_instructors(tx, &ids("coach_id").into_iter().collect::<Vec<_>>()).await?;
    Ok(out)
}

fn at(sites: &HashMap<Uuid, Site>, club: Uuid) -> Result<&Site> {
    sites.get(&club).ok_or_else(|| Error::Broken(anyhow::anyhow!("the schedule of club {club} is not held")))
}

/// Writes one row and says what it is here, with its version. A refusal is about this row alone.
pub async fn put(tx: &mut PgConnection, by: &By, sites: &HashMap<Uuid, Site>, file: &str, r: Ref<'_>, values: &Value) -> Result<(Uuid, i32)> {
    let mut one = tx.begin().await?;
    let id = put_now(&mut one, by, sites, file, r, values).await?;
    let sql = format!("SELECT version FROM {} WHERE id = $1", imports::table(file));
    let version: i32 = sqlx::query_scalar(fixed(sql)).bind(id).fetch_one(&mut *one).await?;
    one.commit().await?;
    Ok((id, version))
}

async fn put_now(tx: &mut PgConnection, by: &By, sites: &HashMap<Uuid, Site>, file: &str, r: Ref<'_>, values: &Value) -> Result<Uuid> {
    let known = kind(file).ok_or_else(|| Error::Broken(anyhow::anyhow!("{file} holds no classes")))?;
    if r.system == HARBOR_SOURCE && outside::find(tx, known, r).await?.is_none() {
        // An export of this same Harbor names what is already here.
        let sql = format!("SELECT id FROM {} WHERE id::text = $1", imports::table(file));
        let here: Option<Uuid> = sqlx::query_scalar(fixed(sql)).bind(r.value).fetch_optional(&mut *tx).await?;
        if let Some(id) = here {
            outside::link(tx, known, r, id).await?;
        }
    }
    let row = values.clone();
    match file {
        "class_types" => class_type(tx, r, serde_json::from_value(row)?).await,
        "rooms" => room(tx, r, serde_json::from_value(row)?).await,
        "coaches" => coach(tx, r, serde_json::from_value(row)?).await,
        "class_series" => series(tx, sites, r, serde_json::from_value(row)?).await,
        "class_sessions" => day(tx, by, sites, r, serde_json::from_value(row)?).await,
        _ => booking(tx, by, r, serde_json::from_value(row)?).await,
    }
}

/// Links the row to the record that is the same, or to an id for a new one. Says whether it has to be made.
async fn found_or_new(tx: &mut PgConnection, kind: &str, r: Ref<'_>, same: Option<Uuid>) -> Result<(Uuid, bool)> {
    let id = same.unwrap_or_else(Uuid::now_v7);
    outside::link(tx, kind, r, id).await?;
    Ok((id, same.is_none()))
}

const UNLINKED: &str = "NOT EXISTS (SELECT 1 FROM bookings.external_ref e WHERE e.kind = $1 AND e.system = $2 AND e.record_id = t.id)";

async fn class_type(tx: &mut PgConnection, r: Ref<'_>, t: ClassType) -> Result<Uuid> {
    if let Some(id) = outside::find(tx, "activity", r).await? {
        return Ok(id);
    }
    let same: Option<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT t.id FROM bookings.activity t JOIN bookings.activity_kind k ON k.code = t.kind
         WHERE lower(t.name) = lower($3) AND k.books = 'place' AND t.state = 'offered' AND {UNLINKED} ORDER BY t.created_at, t.id LIMIT 1"
    )))
    .bind("activity")
    .bind(r.system)
    .bind(&t.name)
    .fetch_optional(&mut *tx)
    .await?;
    let (id, new) = found_or_new(tx, "activity", r, same).await?;
    if new {
        sqlx::query("INSERT INTO bookings.activity_group (id, name) VALUES ($1, 'Classes') ON CONFLICT (lower(name)) DO NOTHING")
            .bind(Uuid::now_v7())
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO bookings.activity (id, group_id, kind, name, description, minutes, capacity, rule_id)
             SELECT $1, g.id, 'class', $2, $3, $4, $5, r.id FROM bookings.activity_group g, bookings.booking_rule r WHERE lower(g.name) = 'classes' AND r.is_default",
        )
        .bind(id)
        .bind(&t.name)
        .bind(&t.description)
        .bind(t.minutes)
        .bind(t.capacity)
        .execute(tx)
        .await?;
    }
    Ok(id)
}

async fn room(tx: &mut PgConnection, r: Ref<'_>, room: Room) -> Result<Uuid> {
    if let Some(id) = outside::find(tx, "space", r).await? {
        return Ok(id);
    }
    let same: Option<Uuid> = sqlx::query_scalar("SELECT id FROM bookings.space WHERE club_id = $1 AND lower(name) = lower($2)")
        .bind(room.club_id)
        .bind(&room.name)
        .fetch_optional(&mut *tx)
        .await?;
    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bookings.external_ref WHERE kind = 'space' AND system = $1 AND record_id = $2)")
        .bind(r.system)
        .bind(same)
        .fetch_one(&mut *tx)
        .await?;
    if taken {
        return Err(Error::invalid("name", format!("Another row is {} at this club already. Give one of them another name.", room.name)));
    }
    let (id, new) = found_or_new(tx, "space", r, same).await?;
    if new {
        sqlx::query("INSERT INTO bookings.space (id, club_id, kind, name, holds) VALUES ($1, $2, 'room', $3, $4)")
            .bind(id)
            .bind(room.club_id)
            .bind(&room.name)
            .bind(room.holds.filter(|h| *h > 0))
            .execute(tx)
            .await?;
    }
    Ok(id)
}

async fn coach(tx: &mut PgConnection, r: Ref<'_>, coach: Coach) -> Result<Uuid> {
    if let Some(id) = outside::find(tx, "instructor", r).await? {
        return Ok(id);
    }
    let same: Option<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT t.id FROM bookings.instructor t WHERE lower(t.name) = lower($3) AND t.state = 'active' AND {UNLINKED} ORDER BY t.created_at, t.id LIMIT 1"
    )))
    .bind("instructor")
    .bind(r.system)
    .bind(&coach.name)
    .fetch_optional(&mut *tx)
    .await?;
    let (id, new) = found_or_new(tx, "instructor", r, same).await?;
    if new {
        sqlx::query("INSERT INTO bookings.instructor (id, name) VALUES ($1, $2)").bind(id).bind(&coach.name).execute(tx).await?;
    }
    Ok(id)
}

/// The coach on a class, who from now on works at this club too.
async fn teaches(tx: &mut PgConnection, club: Uuid, coach: Option<Uuid>) -> Result<Vec<Assign>> {
    let Some(instructor_id) = coach else { return Ok(Vec::new()) };
    sqlx::query("INSERT INTO bookings.instructor_club (instructor_id, club_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(instructor_id)
        .bind(club)
        .execute(tx)
        .await?;
    // Harbor may know nothing yet about what they are qualified for, and they teach this already.
    Ok(vec![Assign { instructor_id, role: None, reason: Some("Taught it before the club moved".into()) }])
}

/// A series and a session keep the class and the club they started with.
async fn same_class(tx: &mut PgConnection, kind: &str, r: Ref<'_>, class: Uuid, club: Uuid) -> Result<()> {
    let Some(id) = outside::find(tx, kind, r).await? else { return Ok(()) };
    let table = if kind == "pattern" { "bookings.pattern" } else { "bookings.session" };
    let was: (Uuid, Uuid) = sqlx::query_as(fixed(format!("SELECT activity_id, club_id FROM {table} WHERE id = $1"))).bind(id).fetch_one(tx).await?;
    if was != (class, club) {
        return Err(Error::invalid("class_type_id", "This was another class or club before. Send the new one under an id of its own."));
    }
    Ok(())
}

async fn series(tx: &mut PgConnection, sites: &HashMap<Uuid, Site>, r: Ref<'_>, s: Series) -> Result<Uuid> {
    same_class(tx, "pattern", r, s.class_type_id, s.club_id).await?;
    let staff = teaches(tx, s.club_id, s.coach_id).await?;
    let n = NewPattern {
        activity_id: s.class_type_id,
        club_id: s.club_id,
        space_id: s.room_id,
        offering_id: None,
        part_id: None,
        weekdays: WEEKDAYS.iter().zip(1..).filter(|(d, _)| s.weekdays.iter().any(|w| w == *d)).map(|(_, n)| n).collect(),
        at_time: s.at_time,
        minutes: s.minutes,
        capacity: s.capacity,
        starts_on: s.starts_on,
        ends_on: s.ends_on,
        weeks_ahead: None,
        publishes: true,
        setup_minutes: None,
        turnover_minutes: None,
        staff,
        dry_run: false,
    };
    outside::put_pattern(tx, at(sites, s.club_id)?, r, &n).await
}

async fn day(tx: &mut PgConnection, by: &By, sites: &HashMap<Uuid, Site>, r: Ref<'_>, d: Day) -> Result<Uuid> {
    same_class(tx, "session", r, d.class_type_id, d.club_id).await?;
    let site = at(sites, d.club_id)?;
    let date = d.series_date.unwrap_or_else(|| time::local(site.zone, d.starts_at).date());
    let make = Make {
        space_id: d.room_id,
        minutes: d.minutes,
        capacity: d.capacity,
        staff: teaches(tx, d.club_id, d.coach_id).await?,
        pattern: d.series_id.map(|s| (s, date)),
        publish: true,
        ..Make::new(d.class_type_id, d.starts_at)
    };
    let cancelled = (d.state.as_deref() == Some("cancelled")).then(|| d.cancel_reason.unwrap_or_else(|| "Cancelled".into()));
    outside::put_session(tx, by, site, r, &make, cancelled.as_deref()).await
}

async fn booking(tx: &mut PgConnection, by: &By, r: Ref<'_>, b: Booked) -> Result<Uuid> {
    let off: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bookings.session WHERE id = $1 AND state = 'cancelled')")
        .bind(b.session_id)
        .fetch_one(&mut *tx)
        .await?;
    let copy = OutsideBooking {
        session_id: b.session_id,
        person_id: b.person_id,
        booked_by_id: None,
        state: if off { "cancelled".into() } else { b.state },
        late: b.late.unwrap_or(false),
        made_at: b.booked_at,
    };
    outside::put_booking(tx, by, r, &copy).await
}

/// Takes back what a complete export no longer has, when it is still ahead and still run there.
pub async fn gone(tx: &mut PgConnection, by: &By, file: &str, source: &str) -> Result<()> {
    let Some(kind) = kind(file).filter(|_| !once(file)) else { return Ok(()) };
    let sql = match kind {
        "pattern" => {
            "SELECT p.club_id, r.target_id FROM platform.import_record r JOIN bookings.pattern p ON p.id = r.target_id
             WHERE r.source = $1 AND r.file = $2 AND r.gone_at IS NOT NULL AND NOT p.makes AND (p.ends_on IS NULL OR p.ends_on >= platform.today(p.club_id))
               AND platform.runner(p.club_id, 'classes', NULL, p.activity_id) IS DISTINCT FROM 'here' ORDER BY 1, 2"
        }
        "session" => {
            "SELECT s.club_id, r.target_id FROM platform.import_record r JOIN bookings.session s ON s.id = r.target_id
             WHERE r.source = $1 AND r.file = $2 AND r.gone_at IS NOT NULL AND s.state = 'published' AND s.starts_at > now()
               AND platform.runner(s.club_id, 'classes', NULL, s.activity_id) IS DISTINCT FROM 'here' ORDER BY 1, 2"
        }
        _ => {
            "SELECT s.club_id, r.target_id FROM platform.import_record r JOIN bookings.booking b ON b.id = r.target_id JOIN bookings.session s ON s.id = b.session_id
             WHERE r.source = $1 AND r.file = $2 AND r.gone_at IS NOT NULL AND b.state IN ('booked', 'waiting') AND s.starts_at > now()
               AND platform.runner(s.club_id, 'classes', NULL, s.activity_id) IS DISTINCT FROM 'here' ORDER BY 1, 2"
        }
    };
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(sql).bind(source).bind(file).fetch_all(&mut *tx).await?;
    for club in rows.iter().map(|r| r.0).collect::<BTreeSet<_>>() {
        lock_schedule(tx, club).await?;
    }
    for (_, id) in rows {
        outside::gone(tx, by, kind, id).await?;
    }
    Ok(())
}

/// Weekly patterns of some types of class at a club, or of every type that is not run apart from the club.
async fn patterns_of(tx: &mut PgConnection, club: Uuid, activities: Option<&[Uuid]>, makes: bool) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT p.id FROM bookings.pattern p WHERE p.club_id = $1 AND p.makes = $3 AND (p.activity_id = ANY($2) OR $2::uuid[] IS NULL AND NOT EXISTS
           (SELECT 1 FROM platform.run_by r WHERE r.club_id = $1 AND r.area = 'classes' AND r.activity_id = p.activity_id AND r.runner = 'here')) ORDER BY p.id",
    )
    .bind(club)
    .bind(activities)
    .bind(makes)
    .fetch_all(tx)
    .await?)
}

/// Harbor makes these classes from now on. The caller holds the club's schedule and has changed who runs them.
pub async fn take_over(tx: &mut PgConnection, actor: &Value, club: Uuid, activities: Option<&[Uuid]>) -> Result<()> {
    let site = site(tx, club).await?;
    let by = By::from(actor.clone());
    let coaches: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT s.instructor_id FROM bookings.pattern_staff s JOIN bookings.pattern p ON p.id = s.pattern_id WHERE p.club_id = $1 AND s.live",
    )
    .bind(club)
    .fetch_all(&mut *tx)
    .await?;
    lock_instructors(tx, &coaches).await?;
    for pattern in patterns_of(tx, club, activities, false).await? {
        outside::take_over(tx, &by, &site, pattern).await?;
    }
    Ok(())
}

/// The current system makes these classes again. The caller holds the club's schedule and follows that system.
pub async fn give_back(tx: &mut PgConnection, club: Uuid, activities: Option<&[Uuid]>) -> Result<()> {
    for pattern in patterns_of(tx, club, activities, true).await? {
        outside::give_back(tx, pattern).await?;
    }
    Ok(())
}

/// What ids in a list of changed classes stand for, for a person to read.
pub async fn names(db: &mut PgConnection, ids: &[Uuid]) -> Result<HashMap<String, String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT id::text, name FROM bookings.activity WHERE id = ANY($1) UNION ALL SELECT id::text, name FROM bookings.space WHERE id = ANY($1)
         UNION ALL SELECT id::text, name FROM bookings.instructor WHERE id = ANY($1)
         UNION ALL SELECT s.id::text, coalesce(s.title, a.name) || ' on ' || to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD HH24:MI')
           FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id JOIN platform.club c ON c.id = s.club_id WHERE s.id = ANY($1)
         UNION ALL SELECT p.id::text, a.name || ' at ' || to_char(p.at_time, 'HH24:MI') FROM bookings.pattern p JOIN bookings.activity a ON a.id = p.activity_id WHERE p.id = ANY($1)
         UNION ALL SELECT id::text, name FROM platform.club WHERE id = ANY($1) UNION ALL SELECT id::text, name FROM catalog.plan WHERE id = ANY($1)
         UNION ALL SELECT id::text, first_name || ' ' || last_name FROM people.person WHERE id = ANY($1)
         UNION ALL SELECT id::text, name FROM people.household WHERE id = ANY($1)
         UNION ALL SELECT m.id::text, p.name FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id WHERE m.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Who writes for an import: nobody is told and nothing is charged.
pub fn quiet(actor: &Value) -> By {
    By::quietly(if actor.is_null() { json!({ "kind": "command", "name": "Import" }) } else { actor.clone() })
}
