//! The minutes a room is kept free around what is in it: to set it up before, and to clear it after.
//!
//! A class or a closure is made with the minutes the room asks for then, and keeps them when the room's change.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::floors::{Meeting, uses};
use super::{setup, site, within};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};

/// The most there can be on one side.
pub const MOST: i32 = 240;
/// How many of them are named.
const LISTED: usize = 20;

/// Some time in a room, and the minutes around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stay {
    pub starts: DateTime<Utc>,
    pub ends: DateTime<Utc>,
    pub setup: i32,
    pub turnover: i32,
}

impl Stay {
    /// From when the room is needed.
    pub fn from(&self) -> DateTime<Utc> {
        self.starts - Duration::minutes(self.setup.into())
    }
    pub fn to(&self) -> DateTime<Utc> {
        self.ends + Duration::minutes(self.turnover.into())
    }
}

/// A time somebody wants to keep a room for. Minutes that are not said are the room's own.
#[derive(Clone, Copy, Debug)]
pub struct Asked {
    pub starts: DateTime<Utc>,
    pub ends: DateTime<Utc>,
    pub setup: Option<i32>,
    pub turnover: Option<i32>,
}

impl Asked {
    pub fn usual(starts: DateTime<Utc>, ends: DateTime<Utc>) -> Self {
        Self { starts, ends, setup: None, turnover: None }
    }
}

pub fn allowed(setup: Option<i32>, turnover: Option<i32>) -> Result<()> {
    within("setup_minutes", setup.unwrap_or(0), 0, MOST)?;
    within("turnover_minutes", turnover.unwrap_or(0), 0, MOST)
}

/// What a class needs when nobody says otherwise. Of the times after it, the room's and the activity's, the longer one counts.
#[derive(FromRow, Clone, Copy, Debug, Default, PartialEq)]
pub struct Usual {
    pub setup: i32,
    pub turnover: i32,
    /// The activity's alone.
    pub activity: i32,
}

pub async fn usual(db: &mut PgConnection, club: Uuid, activity: Uuid, space: Option<Uuid>) -> Result<Usual> {
    let found: Option<Usual> = sqlx::query_as(
        "SELECT coalesce(s.setup_minutes, 0) AS setup, greatest(s.clearing_minutes, a.turnover_minutes) AS turnover, a.turnover_minutes AS activity
         FROM bookings.activity_at a LEFT JOIN bookings.space s ON s.id = $3 WHERE a.id = $1 AND a.club_id = $2",
    )
    .bind(activity)
    .bind(club)
    .bind(space)
    .fetch_optional(db)
    .await?;
    Ok(found.unwrap_or_default())
}

impl Usual {
    /// The minutes of a class that goes from a room where `self` is usual to one where `there` is.
    /// It takes those of the new room. Others, which somebody chose for it, go with it.
    pub fn taken_to(&self, there: &Usual, (setup, turnover): (i32, i32)) -> (i32, i32) {
        let setup = if setup == 0 || setup == self.setup { there.setup } else { setup };
        let turnover = if turnover == self.activity || turnover == self.turnover { there.turnover } else { turnover };
        (setup, turnover)
    }
}

/// What a closure or a rental needs in a room. Somebody who works on the room itself needs nothing around it.
pub async fn of_hold(db: &mut PgConnection, space: Uuid, kind: &str) -> Result<(i32, i32)> {
    if kind == "upkeep" {
        return Ok((0, 0));
    }
    Ok(sqlx::query_as("SELECT setup_minutes, clearing_minutes FROM bookings.space WHERE id = $1").bind(space).fetch_one(db).await?)
}

/// Something from now on in a space, or in one that shares a part of its floor.
#[derive(FromRow, Clone, Debug)]
struct Ahead {
    id: Uuid,
    /// It is in the space itself.
    here: bool,
    starts: DateTime<Utc>,
    ends: DateTime<Utc>,
    setup: i32,
    turnover: i32,
    /// What it has now differs from that.
    keeps: bool,
    pattern_id: Option<Uuid>,
}

/// Everything ahead in the order of time, as if all in this space had these minutes.
async fn ahead(db: &mut PgConnection, space: Uuid, (setup, clearing): (i32, i32)) -> Result<Vec<Ahead>> {
    Ok(sqlx::query_as(
        "SELECT id, here, starts, ends, CASE WHEN here THEN new_setup ELSE setup END AS setup, CASE WHEN here THEN new_turnover ELSE turnover END AS turnover,
           here AND (setup, turnover) <> (new_setup, new_turnover) AS keeps, pattern_id
         FROM (SELECT u.source_id AS id, u.space_id = $1 AS here, coalesce(s.starts_at, h.starts_at) AS starts, coalesce(s.ends_at, h.ends_at) AS ends,
             coalesce(s.setup_minutes, h.setup_minutes) AS setup, coalesce(s.turnover_minutes, h.turnover_minutes) AS turnover, s.pattern_id,
             CASE WHEN h.kind = 'upkeep' THEN 0 ELSE $2 END AS new_setup, CASE WHEN h.kind = 'upkeep' THEN 0 ELSE greatest($3, a.turnover_minutes) END AS new_turnover
           FROM bookings.space_use u LEFT JOIN bookings.session s ON s.id = u.source_id LEFT JOIN bookings.space_hold h ON h.id = u.source_id
           LEFT JOIN bookings.activity_at a ON a.id = s.activity_id AND a.club_id = s.club_id
           WHERE u.live AND u.space_id = ANY (ARRAY(SELECT spaces.touching($1))) AND u.during && tstzrange(now(), NULL)) x
         ORDER BY starts, id",
    )
    .bind(space)
    .bind(setup)
    .bind(clearing)
    .fetch_all(db)
    .await?)
}

/// Pairs that would stand closer together than their minutes allow. At least one of each is in the space itself.
fn too_close(all: &[Ahead]) -> Vec<(&Ahead, &Ahead)> {
    let mut out = Vec::new();
    for (n, a) in all.iter().enumerate() {
        let soon = a.ends + Duration::minutes((2 * MOST).into());
        for b in all[n + 1..].iter().take_while(|b| b.starts < soon) {
            let needs = Duration::minutes((a.turnover + b.setup).into());
            if (a.here || b.here) && b.starts >= a.ends && b.starts < a.ends + needs {
                out.push((a, b));
            }
        }
    }
    out
}

/// Weekly classes that stand next to each other like that, week after week.
fn weekly(close: &[(&Ahead, &Ahead)]) -> BTreeSet<Uuid> {
    let both = close.iter().filter_map(|(a, b)| Some([(a.here, a.pattern_id?), (b.here, b.pattern_id?)]));
    both.flatten().filter(|(here, _)| *here).map(|(_, id)| id).collect()
}

/// When a room asks for more minutes, weekly classes that stand closer than that go on as they are. The weeks still to be made would find no room otherwise.
pub async fn keep_weekly(tx: &mut PgConnection, space: Uuid, was: (i32, i32), now: (i32, i32)) -> Result<()> {
    let all = ahead(tx, space, now).await?;
    let stay: Vec<Uuid> = weekly(&too_close(&all)).into_iter().collect();
    sqlx::query(
        "UPDATE bookings.pattern p SET setup_minutes = coalesce(p.setup_minutes, $2), turnover_minutes = coalesce(p.turnover_minutes, greatest($3, a.turnover_minutes)),
           version = version + 1, updated_at = now()
         FROM bookings.activity_at a WHERE p.id = ANY($1) AND a.id = p.activity_id AND a.club_id = p.club_id AND (p.setup_minutes IS NULL OR p.turnover_minutes IS NULL)",
    )
    .bind(stay)
    .bind(was.0)
    .bind(was.1)
    .execute(tx)
    .await?;
    Ok(())
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SpaceMinutes {
    /// Minutes to set it up before each use, 240 at most.
    pub setup_minutes: i32,
    /// Minutes to clear it after each use, 240 at most.
    pub clearing_minutes: i32,
}

/// What other minutes around each use of a space would mean for what is booked there already.
#[derive(Serialize, ToSchema)]
pub struct SpaceAhead {
    /// How many bookings from now on were made with other minutes than these. They keep their own.
    pub keep: i64,
    /// How many bookings from now on stand closer to the next one than these minutes allow. They stay where they are.
    pub too_close: i64,
    /// The first 20 pairs of them, in the order of time.
    pub pairs: Vec<Meeting>,
    /// How many weekly classes stand that close every week. They go on as they are, in the weeks still to come as well.
    pub weekly: i64,
}

/// See what other minutes around each use of a space would mean for what is booked there. Nothing is changed.
#[utoipa::path(get, path = "/v1/spaces/{id}/ahead", operation_id = "readSpaceAhead", tag = "Schedule", params(("id" = Uuid, Path), SpaceMinutes),
    responses((status = 200, body = SpaceAhead), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<SpaceMinutes>) -> Result<Json<SpaceAhead>> {
    caller.need_any(&["schedule.read"])?;
    within("setup_minutes", q.setup_minutes, 0, MOST)?;
    within("clearing_minutes", q.clearing_minutes, 0, MOST)?;
    let mut db = app.pool.acquire().await?;
    let club = setup::space(&mut db, id).await?.club_id;
    caller.need_of("schedule.read", club, "space")?;
    let site = site(&mut db, club).await?;
    let all = ahead(&mut db, id, (q.setup_minutes, q.clearing_minutes)).await?;
    let close = too_close(&all);
    let first = &close[..close.len().min(LISTED)];
    let named = uses(&mut db, &site, &first.iter().flat_map(|(a, b)| [a.id, b.id]).collect::<Vec<_>>()).await?;
    let find = |a: &Ahead| named.iter().find(|n| n.id == a.id).cloned().ok_or_else(|| Error::not_found("booking"));
    Ok(Json(SpaceAhead {
        keep: all.iter().filter(|a| a.keeps).count() as i64,
        too_close: close.iter().flat_map(|(a, b)| [a.id, b.id]).collect::<BTreeSet<_>>().len() as i64,
        pairs: first.iter().map(|(a, b)| Ok(Meeting { one: find(a)?, other: find(b)? })).collect::<Result<_>>()?,
        weekly: weekly(&close).len() as i64,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(here: bool, starts: i64, ends: i64, (setup, turnover): (i32, i32)) -> Ahead {
        let at = |m| DateTime::UNIX_EPOCH + Duration::minutes(m);
        Ahead { id: Uuid::now_v7(), here, starts: at(starts), ends: at(ends), setup, turnover, keeps: false, pattern_id: Some(Uuid::now_v7()) }
    }

    #[test]
    fn two_that_stand_closer_than_their_minutes_are_found() {
        let (a, b, c) = (one(true, 0, 60, (10, 15)), one(true, 60, 120, (10, 15)), one(true, 145, 200, (10, 15)));
        let all = [a, b, c];
        let close = too_close(&all);
        assert_eq!(close.len(), 1);
        assert_eq!((close[0].0.id, close[0].1.id), (all[0].id, all[1].id));
        assert_eq!(weekly(&close).len(), 2);
    }

    #[test]
    fn what_is_on_another_part_counts_with_its_own_minutes_and_two_on_other_parts_do_not() {
        let all = [one(false, 0, 60, (0, 0)), one(false, 0, 60, (0, 20)), one(true, 65, 90, (10, 0)), one(false, 90, 120, (0, 0))];
        assert_eq!(too_close(&all).len(), 2);
        // Only the one in the room itself goes on with what it has.
        assert_eq!(weekly(&too_close(&all)).len(), 1);
    }

    #[test]
    fn a_class_takes_the_minutes_of_its_new_room_and_keeps_those_chosen_for_it() {
        let (here, there) = (Usual { setup: 5, turnover: 15, activity: 10 }, Usual { setup: 20, turnover: 30, activity: 10 });
        assert_eq!(here.taken_to(&there, (5, 15)), (20, 30));
        // Made before the room had any.
        assert_eq!(here.taken_to(&there, (0, 10)), (20, 30));
        assert_eq!(here.taken_to(&there, (45, 0)), (45, 0));
    }
}
