use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::overview::percent;
use super::{Reach, moment, reaches, scope};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};

/// The longest span, 52 weeks. It never reaches into the year before it.
const LONGEST: i64 = 364;
const MOST_ROWS: usize = 500;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportAttendanceAsked {
    /// `club:<id>` for one club. Left out is every club you may see.
    pub scope: Option<String>,
    /// The first day. Left out it follows from `days`.
    pub from: Option<NaiveDate>,
    /// How many days up to the last one, when `from` is left out. Left out is 28.
    pub days: Option<i64>,
    /// The last day. Left out is the last one that is over at all of these clubs, and it cannot be later.
    pub to: Option<NaiveDate>,
    /// `class`, `coach`, `room`, `hour`, `weekday` or `club`. Left out is `class`. By coach it only counts clubs where you may change the schedule.
    pub by: Option<String>,
    /// `before`, as many whole weeks back as the span needs, or `year`, 52 weeks back. Left out is `before`.
    pub against: Option<String>,
    /// Only rows whose name has these words.
    pub search: Option<String>,
    /// `name`, `classes`, `places`, `booked`, `came`, `no_shows`, `late_cancellations`, `not_marked`, `fill`, `average` or `change`. With `-` in front, the largest first.
    pub sort: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportAttendance {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub before_from: NaiveDate,
    pub before_to: NaiveDate,
    pub as_of: DateTime<Utc>,
    /// How many clubs it counts.
    pub clubs: i64,
    /// How many of them had classes on the same day of both spans at least once.
    pub clubs_compared: i64,
    pub total: ReportAttended,
    /// Every day of the span.
    pub days: Vec<ReportAttendedDay>,
    /// At most 500. `found` says how many there are.
    pub rows: Vec<ReportAttendedRow>,
    pub found: i64,
    /// The fill rate of the row in the middle, from 0 to 1.
    pub median_fill: Option<f64>,
}

/// The classes of a span added up. The fill rate is `booked` of `places`.
#[derive(Serialize, ToSchema, Default)]
pub struct ReportAttended {
    pub classes: i64,
    pub places: i64,
    pub booked: i64,
    /// People marked as there.
    pub came: i64,
    pub no_shows: i64,
    pub late_cancellations: i64,
    /// Classes that are over, had bookings, and nobody said who came.
    pub not_marked: i64,
    /// Those who came on days that can be compared: the club had classes on that day and on the same day of the span before.
    pub now: i64,
    /// Those who came on the days before that they are compared with. Null when no day can be compared.
    pub before: Option<i64>,
    /// The change in percent. Null when the earlier number is under 50, where a percentage says nothing.
    pub percent: Option<f64>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportAttendedDay {
    pub day: NaiveDate,
    pub came: i64,
    /// Those who came at the clubs that can be compared on this day.
    pub now: i64,
    pub before: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportAttendedRow {
    /// The class, coach, room or club, the hour from `00` to `23`, the weekday from `1` for Monday, or `none`.
    pub id: String,
    pub name: String,
    /// The club of a room, or of a class that only one club has.
    pub club_name: Option<String>,
    pub sums: ReportAttended,
}

/// What a row stands for, of a session `s` at a club `c`.
pub(super) fn key(by: &str) -> Option<&'static str> {
    Some(match by {
        "class" => "s.activity_id::text",
        "coach" => "st.instructor_id::text",
        "room" => "s.space_id::text",
        "hour" => "to_char(s.starts_at AT TIME ZONE c.time_zone, 'HH24')",
        "weekday" => "extract(isodow FROM s.on_date)::text",
        "club" => "s.club_id::text",
        _ => return None,
    })
}

/// The one coach a class counts for: whoever leads or covers it, and the first of several.
pub(super) const LED: &str = "LEFT JOIN bookings.session_staff st ON st.session_id = s.id AND st.removed_at IS NULL AND st.role <> 'assistant'
  AND NOT EXISTS (SELECT 1 FROM bookings.session_staff e WHERE e.session_id = st.session_id AND e.removed_at IS NULL AND e.role <> 'assistant'
    AND (e.created_at, e.id) < (st.created_at, st.id))";

/// Where somebody may see classes split this way. What is said about one coach takes the permission that pay does.
pub(super) fn reach(caller: &Caller, by: &str) -> Result<(Reach, Reach)> {
    Ok((caller.clubs("schedule.read")?, if by == "coach" { caller.clubs("schedule.write")? } else { None }))
}

fn names(by: &str) -> Option<&'static str> {
    Some(match by {
        "class" => "SELECT a.id::text, a.name, c.name FROM bookings.activity a LEFT JOIN platform.club c ON c.id = a.club_id WHERE a.id::text = ANY($1)",
        "coach" => "SELECT id::text, name, NULL::text FROM bookings.instructor WHERE id::text = ANY($1)",
        "room" => "SELECT r.id::text, r.name, c.name FROM bookings.space r JOIN platform.club c ON c.id = r.club_id WHERE r.id::text = ANY($1)",
        "club" => "SELECT id::text, name, NULL::text FROM platform.club WHERE id::text = ANY($1)",
        _ => return None,
    })
}

const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

#[derive(FromRow)]
struct Group {
    key: Option<String>,
    day: Option<NaiveDate>,
    /// 1 for a row, 2 for a day, 3 for all of it.
    part: i32,
    classes: i64,
    places: i64,
    booked: i64,
    came: i64,
    no_shows: i64,
    late_cancellations: i64,
    not_marked: i64,
    now: i64,
    before: i64,
    comparable: bool,
    clubs_compared: i64,
}

impl Group {
    fn sums(&self) -> ReportAttended {
        let before = self.comparable.then_some(self.before);
        ReportAttended {
            classes: self.classes,
            places: self.places,
            booked: self.booked,
            came: self.came,
            no_shows: self.no_shows,
            late_cancellations: self.late_cancellations,
            not_marked: self.not_marked,
            now: self.now,
            before,
            percent: before.and_then(|b| percent(self.now, b)),
        }
    }
}

fn part(of: i64, all: i64) -> Option<f64> {
    (all > 0).then(|| of as f64 / all as f64)
}

/// What a row is ordered by. What it does not have stands at the end, whichever way it is ordered.
fn measure(row: &ReportAttendedRow, sort: &str) -> Option<f64> {
    let s = &row.sums;
    let whole = |n: i64| Some(n as f64);
    match sort {
        "classes" => whole(s.classes),
        "places" => whole(s.places),
        "booked" => whole(s.booked),
        "came" => whole(s.came),
        "no_shows" => whole(s.no_shows),
        "late_cancellations" => whole(s.late_cancellations),
        "not_marked" => whole(s.not_marked),
        "fill" => part(s.booked, s.places),
        "average" => part(s.came, s.classes - s.not_marked),
        "change" => s.before.map(|b| (s.now - b) as f64),
        _ => None,
    }
}
const SORTS: [&str; 11] = ["name", "classes", "places", "booked", "came", "no_shows", "late_cancellations", "not_marked", "fill", "average", "change"];

fn order(rows: &mut [ReportAttendedRow], by: &str, sort: &str) {
    let (sort, down) = sort.strip_prefix('-').map_or((sort, false), |s| (s, true));
    let name = |r: &ReportAttendedRow| if matches!(by, "hour" | "weekday") { r.id.clone() } else { r.name.to_lowercase() };
    rows.sort_by_cached_key(|r| (name(r), r.club_name.clone(), r.id.clone()));
    if sort == "name" {
        if down {
            rows.reverse();
        }
        return;
    }
    rows.sort_by(|a, b| match (measure(a, sort), measure(b, sort)) {
        (Some(x), Some(y)) if down => y.total_cmp(&x),
        (Some(x), Some(y)) => x.total_cmp(&y),
        (x, y) => x.is_none().cmp(&y.is_none()),
    });
}

/// Who came to the classes of a span, by class, coach, room, hour, weekday or club, against the span before or a year before.
#[utoipa::path(get, path = "/v1/reports/attendance", operation_id = "readReportAttendance", tag = "Reports", params(ReportAttendanceAsked),
    responses((status = 200, body = ReportAttendance), (status = 422, body = crate::error::Problem)))]
pub async fn report_attendance(State(app): State<App>, caller: Caller, Query(q): Query<ReportAttendanceAsked>) -> Result<Json<ReportAttendance>> {
    let by = q.by.as_deref().unwrap_or("class");
    let key = key(by).ok_or_else(|| Error::invalid("by", "Choose class, coach, room, hour, weekday or club."))?;
    let usual = match by {
        "coach" | "hour" | "weekday" => "name",
        _ => "-came",
    };
    let sort = q.sort.as_deref().unwrap_or(usual);
    if !SORTS.contains(&sort.strip_prefix('-').unwrap_or(sort)) {
        return Err(Error::invalid("sort", "It cannot be sorted by this."));
    }
    let (read, write) = reach(&caller, by)?;
    let mut tx = moment(&app).await?;
    let sees = |club: Uuid| reaches(&read, club) && reaches(&write, club);
    let only = scope(&mut tx, q.scope.as_deref(), sees).await?;
    let clubs: Vec<(Uuid, NaiveDate)> = sqlx::query_as("SELECT id, (now() AT TIME ZONE time_zone)::date FROM platform.club WHERE $1::uuid IS NULL OR id = $1")
        .bind(only)
        .fetch_all(&mut *tx)
        .await?;
    let clubs: Vec<(Uuid, NaiveDate)> = clubs.into_iter().filter(|(id, _)| sees(*id)).collect();
    let over = clubs.iter().map(|(_, today)| *today).min().unwrap_or_else(|| Utc::now().date_naive()) - Days::new(1);
    let to = q.to.unwrap_or(over);
    if to > over {
        return Err(Error::invalid("to", "This day is not over at all of these clubs. Choose an earlier one."));
    }
    let days = q.days.unwrap_or(28);
    if !(1..=LONGEST).contains(&days) {
        return Err(Error::invalid("days", "Choose 1 to 364 days."));
    }
    let from = q.from.unwrap_or(to - Days::new(days as u64 - 1));
    let length = (to - from).num_days() + 1;
    if !(1..=LONGEST).contains(&length) {
        return Err(Error::invalid("from", "Choose a span of 1 day to 52 weeks."));
    }
    if from < NaiveDate::from_ymd_opt(1900, 1, 1).unwrap_or_default() {
        return Err(Error::invalid("from", "Choose a later day."));
    }
    // Whole weeks, so that a Monday is held against a Monday.
    let back = match q.against.as_deref() {
        None | Some("before") => (length + 6) / 7 * 7,
        Some("year") => LONGEST,
        Some(_) => return Err(Error::invalid("against", "Choose before or year.")),
    };
    let earlier = Days::new(back as u64);
    let span: Vec<NaiveDate> = from.iter_days().take(length as usize).collect();
    let days: Vec<NaiveDate> = span.iter().copied().chain(span.iter().map(|d| *d - earlier)).collect();

    let more = match by {
        "coach" => LED,
        "hour" => "JOIN platform.club c ON c.id = s.club_id",
        _ => "",
    };
    let sql = format!(
        "WITH x AS MATERIALIZED (SELECT {key} AS key, s.club_id, s.on_date >= $3 AS now, CASE WHEN s.on_date >= $3 THEN s.on_date ELSE s.on_date + $4::int END AS day,
             s.capacity, s.taken, s.came, s.missed, s.cancelled_late, {} AS open
           FROM {} {more} WHERE {}),
         both_days AS (SELECT club_id, day FROM x GROUP BY 1, 2 HAVING bool_or(now) AND bool_or(NOT now))
         SELECT x.key, x.day, grouping(x.key, x.day) AS part, count(*) FILTER (WHERE now) AS classes, coalesce(sum(capacity) FILTER (WHERE now), 0)::bigint AS places,
           coalesce(sum(taken) FILTER (WHERE now), 0)::bigint AS booked, coalesce(sum(came) FILTER (WHERE now), 0)::bigint AS came,
           coalesce(sum(missed) FILTER (WHERE now), 0)::bigint AS no_shows, coalesce(sum(cancelled_late) FILTER (WHERE now), 0)::bigint AS late_cancellations,
           count(*) FILTER (WHERE now AND open) AS not_marked, coalesce(sum(came) FILTER (WHERE now AND b.day IS NOT NULL), 0)::bigint AS now,
           coalesce(sum(came) FILTER (WHERE NOT now AND b.day IS NOT NULL), 0)::bigint AS before, count(b.day) > 0 AS comparable,
           (SELECT count(DISTINCT club_id) FROM both_days) AS clubs_compared
         FROM x LEFT JOIN both_days b ON b.club_id = x.club_id AND b.day = x.day GROUP BY GROUPING SETS ((x.key), (x.day), ())",
        super::numbers::NOT_MARKED,
        super::numbers::CLASSES,
        super::numbers::CLASSES_OF,
    );
    let ids: Vec<Uuid> = clubs.iter().map(|(id, _)| *id).collect();
    let groups: Vec<Group> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&ids).bind(&days).bind(from).bind(back as i32).fetch_all(&mut *tx).await?;

    let known: BTreeMap<String, (String, Option<String>)> = match names(by) {
        None => BTreeMap::new(),
        Some(sql) => {
            let keys: Vec<&str> = groups.iter().filter_map(|g| g.key.as_deref()).collect();
            let named: Vec<(String, String, Option<String>)> = sqlx::query_as(sql).bind(keys).fetch_all(&mut *tx).await?;
            named.into_iter().map(|(id, name, club)| (id, (name, club))).collect()
        }
    };
    tx.commit().await?;

    let mut total = ReportAttended::default();
    let mut clubs_compared = 0;
    let mut by_day: BTreeMap<NaiveDate, ReportAttendedDay> = span.iter().map(|d| (*d, ReportAttendedDay { day: *d, came: 0, now: 0, before: None })).collect();
    let mut rows = Vec::new();
    for g in groups {
        let sums = g.sums();
        match (g.part, g.day) {
            (3, _) => (total, clubs_compared) = (sums, g.clubs_compared),
            (2, Some(day)) => {
                by_day.insert(day, ReportAttendedDay { day, came: sums.came, now: sums.now, before: sums.before });
            }
            _ => {
                let (name, club_name) = match (&g.key, by) {
                    (None, "coach") => ("No coach".into(), None),
                    (None, _) => ("No room".into(), None),
                    (Some(hour), "hour") => (format!("{hour}:00"), None),
                    (Some(day), "weekday") => (day.parse().ok().and_then(|n: usize| WEEKDAYS.get(n.wrapping_sub(1))).copied().unwrap_or_default().into(), None),
                    (Some(id), _) => known.get(id).cloned().unwrap_or_default(),
                };
                rows.push(ReportAttendedRow { id: g.key.unwrap_or_else(|| "none".into()), name, club_name, sums });
            }
        }
    }
    let words: Vec<String> = q.search.unwrap_or_default().to_lowercase().split_whitespace().map(Into::into).collect();
    rows.retain(|r| {
        let its = format!("{} {}", r.name, r.club_name.as_deref().unwrap_or_default()).to_lowercase();
        words.iter().all(|w| its.contains(w))
    });
    let mut fills: Vec<f64> = rows.iter().filter_map(|r| part(r.sums.booked, r.sums.places)).collect();
    fills.sort_by(f64::total_cmp);
    let half = fills.len() / 2;
    let median_fill = fills.get(half).map(|high| if fills.len() % 2 == 1 { *high } else { (high + fills[half - 1]) / 2.0 });
    order(&mut rows, by, sort);
    let found = rows.len() as i64;
    rows.truncate(MOST_ROWS);
    Ok(Json(ReportAttendance {
        from,
        to,
        before_from: from - earlier,
        before_to: to - earlier,
        as_of: Utc::now(),
        clubs: ids.len() as i64,
        clubs_compared,
        total,
        days: by_day.into_values().collect(),
        rows,
        found,
        median_fill,
    }))
}
