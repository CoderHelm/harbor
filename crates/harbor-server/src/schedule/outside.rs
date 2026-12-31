//! The schedule of another system, copied in while a club is moving. Each copy keeps its outside id, so sending it again
//! changes it and never makes a second one. Nobody is told and nothing is charged.
//!
//! Harbor still refuses two things in one room and an instructor in two places: the caller gets the reason and decides.

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use super::patterns::{self, NewPattern};
use super::sessions::{self, Make, SessionChange};
use super::{By, Said, Site, time};
use crate::error::{Error, Result};

/// A record in another system.
#[derive(Clone, Copy)]
pub struct Ref<'a> {
    pub system: &'a str,
    pub value: &'a str,
}

/// What an outside id was copied to. Kinds are `activity`, `space`, `instructor`, `pattern`, `session`, `booking`, `hold` and `away`.
pub async fn find(db: &mut PgConnection, kind: &str, r: Ref<'_>) -> Result<Option<Uuid>> {
    let row: Option<(Uuid,)> = sqlx::query_as("SELECT record_id FROM bookings.external_ref WHERE kind = $1 AND system = $2 AND value = $3")
        .bind(kind)
        .bind(r.system)
        .bind(r.value)
        .fetch_optional(db)
        .await?;
    Ok(row.map(|r| r.0))
}

/// Notes the outside id of a record that is already here, such as a room or a coach.
pub async fn link(tx: &mut PgConnection, kind: &str, r: Ref<'_>, record: Uuid) -> Result<()> {
    sqlx::query("INSERT INTO bookings.external_ref (kind, system, value, record_id) VALUES ($1, $2, $3, $4)")
        .bind(kind)
        .bind(r.system)
        .bind(r.value)
        .bind(record)
        .execute(tx)
        .await?;
    Ok(())
}

/// Copies a weekly pattern. Harbor makes nothing from it until `take_over`. The caller holds the club's schedule.
pub async fn put_pattern(tx: &mut PgConnection, site: &Site, r: Ref<'_>, n: &NewPattern) -> Result<Uuid> {
    let Some(id) = find(tx, "pattern", r).await? else {
        let id = patterns::save(tx, site, n).await?;
        sqlx::query("UPDATE bookings.pattern SET makes = false WHERE id = $1").bind(id).execute(&mut *tx).await?;
        link(tx, "pattern", r, id).await?;
        return Ok(id);
    };
    let changed = sqlx::query(
        "UPDATE bookings.pattern SET space_id = $2, weekdays = $3, at_time = $4, minutes = coalesce($5, minutes), capacity = coalesce($6, capacity), starts_on = $7, ends_on = $8,
           version = version + 1, updated_at = now() WHERE id = $1 AND NOT makes",
    )
    .bind(id)
    .bind(n.space_id)
    .bind(patterns::weekdays(&n.weekdays)?)
    .bind(time::read_clock("at_time", &n.at_time)?)
    .bind(n.minutes)
    .bind(n.capacity)
    .bind(n.starts_on)
    .bind(n.ends_on)
    .execute(&mut *tx)
    .await
    .said()?;
    if changed.rows_affected() == 0 {
        return Err(Error::conflict("Harbor has taken this pattern over, so it is not copied any more."));
    }
    patterns::set_staff(tx, id, &n.staff).await?;
    Ok(id)
}

/// From now on Harbor makes this pattern's sessions, and staff change it here. It carries on after the last session that was
/// copied, and a date that already has one is left alone. The caller holds the club's schedule.
pub async fn take_over(tx: &mut PgConnection, by: &By, site: &Site, pattern: Uuid) -> Result<(Vec<NaiveDate>, Vec<patterns::Gap>)> {
    sqlx::query("UPDATE bookings.pattern SET makes = true, version = version + 1, updated_at = now() WHERE id = $1").bind(pattern).execute(&mut *tx).await?;
    // Sessions Harbor made the last time it ran this pattern were hidden when it was given back.
    sqlx::query(
        "UPDATE bookings.session s SET state = 'published', published_at = now() FROM bookings.pattern p
         WHERE p.id = $1 AND p.publishes AND s.pattern_id = p.id AND s.state = 'planned' AND s.starts_at > now()
           AND NOT EXISTS (SELECT 1 FROM bookings.external_ref WHERE kind = 'session' AND record_id = s.id)",
    )
    .bind(pattern)
    .execute(&mut *tx)
    .await?;
    patterns::extend(tx, by, site, pattern).await
}

/// Copies a session, or brings its copy up to date. `cancelled` holds the reason when it was called off.
/// The caller holds the club's schedule and passes a quiet `By`.
pub async fn put_session(tx: &mut PgConnection, by: &By, site: &Site, r: Ref<'_>, m: &Make, cancelled: Option<&str>) -> Result<Uuid> {
    let known = match (find(tx, "session", r).await?, m.pattern) {
        (Some(id), _) => Some(id),
        // Harbor may have made this date itself while it ran the pattern.
        (None, Some((pattern, date))) => {
            let made: Option<(Uuid,)> = sqlx::query_as(
                "SELECT id FROM bookings.session s WHERE pattern_id = $1 AND pattern_date = $2
                   AND NOT EXISTS (SELECT 1 FROM bookings.external_ref WHERE kind = 'session' AND system = $3 AND record_id = s.id)",
            )
            .bind(pattern)
            .bind(date)
            .bind(r.system)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((id,)) = made {
                link(tx, "session", r, id).await?;
            }
            made.map(|m| m.0)
        }
        _ => None,
    };
    let id = match known {
        None => {
            let id = sessions::make(tx, by, site, m).await?;
            link(tx, "session", r, id).await?;
            id
        }
        Some(id) => {
            let before = sessions::held(tx, by, id).await?;
            if before.state == "cancelled" && cancelled.is_some() {
                return Ok(id);
            }
            let change = SessionChange {
                starts_local: Some(time::write(site.zone, m.starts_at)),
                minutes: m.minutes,
                space_id: Some(m.space_id.map(|s| s.to_string()).unwrap_or_default()),
                // More may be booked there than there are places. Nobody loses theirs here.
                capacity: m.capacity.map(|c| c.max(before.taken)),
                waitlist_size: m.waitlist_size.map(|w| w.max(before.waiting)),
                turnover_minutes: m.turnover_minutes,
                title: Some(m.title.clone().unwrap_or_default()),
                note: Some(m.note.clone().unwrap_or_default()),
                staff: Some(m.staff.clone()),
                tell_members: None,
                tell_coaches: None,
            };
            sessions::alter(tx, by, site, &before, &change, false).await?;
            if m.publish {
                sqlx::query("UPDATE bookings.session SET state = 'published', published_at = now() WHERE id = $1 AND state = 'planned'")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            id
        }
    };
    if let Some(reason) = cancelled {
        let s = sessions::held(tx, by, id).await?;
        sessions::call_off(tx, by, &s, reason).await?;
    }
    Ok(id)
}

/// A booking as the other system has it.
#[derive(Clone)]
pub struct OutsideBooking {
    pub session_id: Uuid,
    pub person_id: Uuid,
    pub booked_by_id: Option<Uuid>,
    /// `booked`, `waiting`, `attended`, `no_show` or `cancelled`.
    pub state: String,
    pub late: bool,
    /// When it was made, which is also its place on the waitlist.
    pub made_at: DateTime<Utc>,
}

/// Takes back what is no longer there. A pattern ends, a session is hidden with its bookings kept, and a booking is cancelled.
/// Copying it again undoes this. The caller holds the club's schedule.
pub async fn gone(tx: &mut PgConnection, by: &By, kind: &str, record: Uuid) -> Result<()> {
    match kind {
        "pattern" => {
            sqlx::query("UPDATE bookings.pattern SET ends_on = greatest(starts_on, platform.today(club_id) - 1), version = version + 1, updated_at = now() WHERE id = $1 AND NOT makes")
                .bind(record)
                .execute(tx)
                .await?;
        }
        "session" => {
            sessions::held(tx, by, record).await?;
            sqlx::query("UPDATE bookings.session SET state = 'planned', version = version + 1, updated_at = now() WHERE id = $1 AND state = 'published' AND starts_at > now()")
                .bind(record)
                .execute(tx)
                .await?;
        }
        _ => {
            sqlx::query(
                "UPDATE bookings.booking b SET state = 'cancelled', cancelled_at = now(), version = b.version + 1, updated_at = now() FROM bookings.session s
                 WHERE b.id = $1 AND s.id = b.session_id AND s.starts_at > now() AND b.state IN ('booked', 'waiting')",
            )
            .bind(record)
            .execute(tx)
            .await?;
        }
    }
    Ok(())
}

/// Gives a pattern back to the other system. Sessions Harbor made from it that nobody booked or changed are hidden until that
/// system sends them. The caller holds the club's schedule.
pub async fn give_back(tx: &mut PgConnection, pattern: Uuid) -> Result<()> {
    sqlx::query("UPDATE bookings.pattern SET makes = false, version = version + 1, updated_at = now() WHERE id = $1").bind(pattern).execute(&mut *tx).await?;
    sqlx::query(
        "UPDATE bookings.session s SET state = 'planned' WHERE pattern_id = $1 AND state = 'published' AND starts_at > now() AND taken + waiting = 0 AND NOT by_hand
           AND NOT EXISTS (SELECT 1 FROM bookings.external_ref WHERE kind = 'session' AND record_id = s.id)",
    )
    .bind(pattern)
    .execute(tx)
    .await?;
    Ok(())
}

/// Copies a booking, or brings its copy up to date. It is taken as it is: no rule is asked and no pack is used.
/// A session that was oversold there gets as many places here. Pass a quiet `By`.
pub async fn put_booking(tx: &mut PgConnection, by: &By, r: Ref<'_>, b: &OutsideBooking) -> Result<Uuid> {
    let s = sessions::held(tx, by, b.session_id).await?;
    if s.state == "cancelled" && b.state != "cancelled" {
        return Err(Error::conflict(format!("{} was cancelled, so nobody can be booked into it.", s.name)));
    }
    let known = find(tx, "booking", r).await?;
    if b.state != "cancelled" {
        let (twice,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM bookings.booking WHERE session_id = $1 AND person_id = $2 AND state <> 'cancelled' AND id IS DISTINCT FROM $3)",
        )
        .bind(b.session_id)
        .bind(b.person_id)
        .bind(known)
        .fetch_one(&mut *tx)
        .await?;
        if twice {
            // The person was there twice under two records that are one now, and this booking was given up for the other.
            if let Some(id) = known {
                return Ok(id);
            }
            return Err(Error::conflict("This person is already booked into this session."));
        }
        sqlx::query(
            "UPDATE bookings.session SET capacity = greatest(capacity, taken + ($2 <> 'waiting')::int), waitlist_size = greatest(waitlist_size, waiting + ($2 = 'waiting')::int)
             WHERE id = $1 AND NOT EXISTS (SELECT 1 FROM bookings.booking WHERE id = $3 AND (state = 'waiting') = ($2 = 'waiting') AND state <> 'cancelled')",
        )
        .bind(b.session_id)
        .bind(&b.state)
        .bind(known)
        .execute(&mut *tx)
        .await?;
    }
    let id = known.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.booking (id, session_id, person_id, booked_by_id, state, late, waiting_since, cancelled_at, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, CASE WHEN $5 = 'cancelled' THEN now() END, $7)
         ON CONFLICT (id) DO UPDATE SET state = excluded.state, late = excluded.late, cancelled_at = excluded.cancelled_at,
           moved_from = CASE WHEN booking.state <> 'cancelled' THEN booking.moved_from END,
           version = booking.version + 1, updated_at = now()",
    )
    .bind(id)
    .bind(b.session_id)
    .bind(b.person_id)
    .bind(b.booked_by_id.filter(|h| *h != b.person_id))
    .bind(&b.state)
    .bind(b.late)
    .bind(b.made_at)
    .execute(&mut *tx)
    .await
    .said()?;
    if known.is_none() {
        link(tx, "booking", r, id).await?;
    }
    Ok(id)
}

/// Time that is no class: a room kept for something, or an instructor who cannot teach.
pub struct Blocked<'a> {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub title: &'a str,
    /// It was taken back there.
    pub removed: bool,
}

/// Copies time a room is kept. `kind` is a row of `hold_kind`.
pub async fn put_hold(tx: &mut PgConnection, r: Ref<'_>, space: Uuid, kind: &str, b: &Blocked<'_>) -> Result<Uuid> {
    let known = find(tx, "hold", r).await?;
    let id = known.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at, removed_at) VALUES ($1, $2, $3, $4, $5, $6, CASE WHEN $7 THEN now() END)
         ON CONFLICT (id) DO UPDATE SET space_id = excluded.space_id, kind = excluded.kind, title = excluded.title, starts_at = excluded.starts_at, ends_at = excluded.ends_at,
           removed_at = excluded.removed_at, version = space_hold.version + 1",
    )
    .bind(id)
    .bind(space)
    .bind(kind)
    .bind(b.title)
    .bind(b.from)
    .bind(b.to)
    .bind(b.removed)
    .execute(&mut *tx)
    .await
    .said()?;
    if known.is_none() {
        link(tx, "hold", r, id).await?;
    }
    Ok(id)
}

/// Copies time an instructor cannot teach.
pub async fn put_away(tx: &mut PgConnection, r: Ref<'_>, instructor: Uuid, b: &Blocked<'_>) -> Result<Uuid> {
    let known = find(tx, "away", r).await?;
    let id = known.unwrap_or_else(Uuid::now_v7);
    sqlx::query(
        "INSERT INTO bookings.instructor_away (id, instructor_id, starts_at, ends_at, reason, ended_at) VALUES ($1, $2, $3, $4, $5, CASE WHEN $6 THEN now() END)
         ON CONFLICT (id) DO UPDATE SET instructor_id = excluded.instructor_id, starts_at = excluded.starts_at, ends_at = excluded.ends_at, reason = excluded.reason,
           ended_at = excluded.ended_at",
    )
    .bind(id)
    .bind(instructor)
    .bind(b.from)
    .bind(b.to)
    .bind(b.title)
    .bind(b.removed)
    .execute(&mut *tx)
    .await
    .said()?;
    if known.is_none() {
        link(tx, "away", r, id).await?;
    }
    Ok(id)
}
