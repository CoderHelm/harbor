use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Datelike, Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::numbers::{ATTENDANCE, CLASSES, CLASSES_OF, CLASSES_ON, NOT_MARKED, Number, find};
use super::overview::percent;
use super::span::Span;
use super::sums::{SPLIT, ready};
use super::{Reach, may, moment, reaches, scope};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};

const MOST_ROWS: usize = 500;
/// The most classes that are read one by one for an answer, and for each coach, which takes longer. Four weeks at 250 clubs, and one.
const MOST_READ: i64 = 400_000;
const MOST_LED: i64 = 100_000;
/// The most days of a club that are counted because their sums are not there yet.
const MOST_COUNTED: usize = 14_000;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportAttendanceAsked {
    /// `club:<id>` for one club, `region:<id>` or `set:<id>` for those in it. Left out is every club you may see.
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
    /// The splits that cannot show every span at these clubs, so that a page can say it before somebody chooses one.
    pub limits: Vec<ReportSplitLimit>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportSplitLimit {
    /// `class`, `coach`, `room` or `hour`.
    pub by: String,
    /// About how many days it can show at once: whole weeks, when it is one at least.
    pub days: i64,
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
    /// Those who came on the days before that they are compared with. Null when `now` is less than half of `came`, as that says nothing about the rest.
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
    /// Those who came at these clubs on the same day of the span before. Null when there are none.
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
        "hour" => "to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'HH24')",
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
    Ok((may(caller, "schedule.read")?, if by == "coach" { may(caller, "schedule.write")? } else { None }))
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

/// Classes added up, for a club, a day or whatever a row stands for.
#[derive(FromRow, Default, Clone)]
struct Group {
    key: Option<String>,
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
}

impl Group {
    fn sums(&self) -> ReportAttended {
        // The change of a few is not the change of all.
        let before = (self.comparable && self.now * 2 >= self.came).then_some(self.before);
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

    fn add(&mut self, other: &Group) {
        self.classes += other.classes;
        self.places += other.places;
        self.booked += other.booked;
        self.came += other.came;
        self.no_shows += other.no_shows;
        self.late_cancellations += other.late_cancellations;
        self.not_marked += other.not_marked;
        self.now += other.now;
        self.before += other.before;
        self.comparable |= other.comparable;
    }
}

/// One club, one day, or all of it.
#[derive(FromRow)]
struct Whole {
    #[sqlx(flatten)]
    sums: Group,
    club_id: Option<Uuid>,
    day: Option<NaiveDate>,
    clubs_compared: i64,
    /// The classes of both spans.
    read: i64,
    /// The days on which a club had classes in only one of the spans.
    alone_clubs: Vec<Uuid>,
    alone_days: Vec<NaiveDate>,
}

/// How the clubs did on each day, from the sums that are kept and, for the days $2 that have none, from the classes.
fn wholes(number: &Number) -> String {
    format!(
        "WITH k AS MATERIALIZED (SELECT club_id, on_date AS day, value, parts FROM platform.report_day
             WHERE number = $6 AND on_date = ANY($5) AND club_id = ANY($1) AND things > 0
             UNION ALL SELECT club_id, day, value, parts FROM ({}) c),
           p AS MATERIALIZED (SELECT club_id, CASE WHEN day >= $3 THEN day ELSE day + $4::int END AS day, min(day) AS on_date, count(*) = 2 AS pair, sum(parts[1]) AS read,
             coalesce(sum(parts[1]) FILTER (WHERE day >= $3), 0) AS classes, coalesce(sum(parts[2]) FILTER (WHERE day >= $3), 0) AS places,
             coalesce(sum(parts[3]) FILTER (WHERE day >= $3), 0) AS booked, coalesce(sum(value) FILTER (WHERE day >= $3), 0) AS came,
             coalesce(sum(parts[4]) FILTER (WHERE day >= $3), 0) AS no_shows, coalesce(sum(parts[5]) FILTER (WHERE day >= $3), 0) AS late_cancellations,
             coalesce(sum(parts[6]) FILTER (WHERE day >= $3), 0) AS not_marked, coalesce(sum(value) FILTER (WHERE day < $3), 0) AS before
             FROM k GROUP BY 1, 2)
         SELECT NULL::text AS key, club_id, day, coalesce(sum(classes), 0)::bigint AS classes, coalesce(sum(places), 0)::bigint AS places, coalesce(sum(booked), 0)::bigint AS booked,
           coalesce(sum(came), 0)::bigint AS came, coalesce(sum(no_shows), 0)::bigint AS no_shows, coalesce(sum(late_cancellations), 0)::bigint AS late_cancellations,
           coalesce(sum(not_marked), 0)::bigint AS not_marked, coalesce(sum(came) FILTER (WHERE pair), 0)::bigint AS now, coalesce(sum(before) FILTER (WHERE pair), 0)::bigint AS before,
           coalesce(bool_or(pair), false) AS comparable, coalesce(sum(read), 0)::bigint AS read,
           CASE WHEN grouping(club_id, day) = 3 THEN (SELECT count(DISTINCT club_id) FROM p WHERE pair) ELSE 0 END AS clubs_compared,
           CASE WHEN grouping(club_id, day) = 3 THEN ARRAY(SELECT club_id FROM p WHERE NOT pair ORDER BY club_id, on_date) ELSE '{{}}' END AS alone_clubs,
           CASE WHEN grouping(club_id, day) = 3 THEN ARRAY(SELECT on_date FROM p WHERE NOT pair ORDER BY club_id, on_date) ELSE '{{}}' END AS alone_days
         FROM p GROUP BY GROUPING SETS ((club_id), (day), ())",
        number.summed()
    )
}

/// The classes for each `key`. For the days $5 from what is kept for all clubs together, less the clubs $6 on the days $7, which have
/// nothing to be compared with. For the days $2 from the classes of the clubs $1.
fn split(key: &str, by: &str) -> String {
    let more = match by {
        "coach" => LED,
        "hour" => "JOIN platform.club c ON c.id = s.club_id",
        _ => "",
    };
    format!(
        "WITH alone AS (SELECT * FROM unnest($6::uuid[], $7::date[]) z (club_id, day)),
           x AS (SELECT key, on_date AS day, parts[1] AS classes, parts[2] AS places, parts[3] AS booked, value AS came, parts[4] AS no_shows, parts[5] AS late_cancellations,
               parts[6] AS not_marked, parts[1] AS compared, value AS came_compared
             FROM platform.report_day_split WHERE split = $4 AND on_date = ANY($5)
             UNION ALL SELECT {key}, s.on_date, 0, 0, 0, 0, 0, 0, 0, -1, -s.came FROM {CLASSES} JOIN alone z ON z.club_id = s.club_id AND z.day = s.on_date {more}
               WHERE s.on_date = ANY($5) AND {CLASSES_ON}
             UNION ALL SELECT {key}, s.on_date, 1, s.capacity, s.taken, s.came, s.missed, s.cancelled_late, {NOT_MARKED}::int,
               (z.day IS NULL)::int, CASE WHEN z.day IS NULL THEN s.came ELSE 0 END
             FROM {CLASSES} LEFT JOIN alone z ON z.club_id = s.club_id AND z.day = s.on_date {more} WHERE {CLASSES_OF})
         SELECT key, coalesce(sum(classes) FILTER (WHERE day >= $3), 0)::bigint AS classes, coalesce(sum(places) FILTER (WHERE day >= $3), 0)::bigint AS places,
           coalesce(sum(booked) FILTER (WHERE day >= $3), 0)::bigint AS booked, coalesce(sum(came) FILTER (WHERE day >= $3), 0)::bigint AS came,
           coalesce(sum(no_shows) FILTER (WHERE day >= $3), 0)::bigint AS no_shows, coalesce(sum(late_cancellations) FILTER (WHERE day >= $3), 0)::bigint AS late_cancellations,
           coalesce(sum(not_marked) FILTER (WHERE day >= $3), 0)::bigint AS not_marked, coalesce(sum(came_compared) FILTER (WHERE day >= $3), 0)::bigint AS now,
           coalesce(sum(came_compared) FILTER (WHERE day < $3), 0)::bigint AS before, coalesce(sum(compared), 0) > 0 AS comparable
         FROM x GROUP BY key"
    )
}

fn part(of: i64, all: i64) -> Option<f64> {
    (all > 0).then_some(of as f64 / all as f64)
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
    let clubs: Vec<(Uuid, NaiveDate)> =
        sqlx::query_as("SELECT id, platform.local(now(), zone_moments, zone_offsets)::date FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)")
            .bind(&only)
            .fetch_all(&mut *tx)
            .await?;
    let there = clubs.len();
    let clubs: Vec<(Uuid, NaiveDate)> = clubs.into_iter().filter(|(id, _)| sees(*id)).collect();
    let Span { from, to, back } = Span::new(clubs.iter().map(|c| c.1).min(), q.from, q.days, q.to, q.against.as_deref())?;
    let length = (to - from).num_days() + 1;
    let earlier = Days::new(back as u64);
    let span: Vec<NaiveDate> = from.iter_days().take(length as usize).collect();
    let days: Vec<NaiveDate> = span.iter().copied().chain(span.iter().map(|d| *d - earlier)).collect();

    let ids: Vec<Uuid> = clubs.iter().map(|(id, _)| *id).collect();
    let number = find(ATTENDANCE).ok_or_else(|| Error::not_found("number"))?;
    let kept = ready(&mut tx, number, &ids, &days).await?;
    let counted: Vec<NaiveDate> = days.iter().copied().filter(|d| !kept.contains(d)).collect();
    if counted.len() * ids.len() > MOST_COUNTED {
        return Err(Error::invalid(
            "sums",
            "Harbor is still adding up these days for all clubs. Look again in an hour, or choose one club or a shorter time now.",
        ));
    }
    let wholes: Vec<Whole> = sqlx::query_as(sqlx::AssertSqlSafe(wholes(number)))
        .bind(&ids)
        .bind(&counted)
        .bind(from)
        .bind(back as i32)
        .bind(&kept)
        .bind(ATTENDANCE)
        .fetch_all(&mut *tx)
        .await?;
    let mut total = ReportAttended::default();
    let mut clubs_compared = 0;
    let mut by_day: BTreeMap<NaiveDate, ReportAttendedDay> = span.iter().map(|d| (*d, ReportAttendedDay { day: *d, came: 0, now: 0, before: None })).collect();
    let mut by_weekday: BTreeMap<u32, Group> = BTreeMap::new();
    let mut groups = Vec::new();
    let (mut read_all, mut alone) = (0, (vec![], vec![]));
    for w in wholes {
        match (w.club_id, w.day) {
            (Some(club), _) if by == "club" => groups.push(Group { key: Some(club.to_string()), ..w.sums }),
            (Some(_), _) => {}
            (None, Some(day)) => {
                let sums = w.sums.sums();
                by_day.insert(day, ReportAttendedDay { day, came: sums.came, now: sums.now, before: w.sums.comparable.then_some(w.sums.before) });
                by_weekday.entry(day.weekday().number_from_monday()).or_default().add(&w.sums);
            }
            (None, None) => (total, clubs_compared, read_all, alone) = (w.sums.sums(), w.clubs_compared, w.read, (w.alone_clubs, w.alone_days)),
        }
    }
    // What is kept is for all clubs together, so it serves only those who see them all.
    let from_kept = |b: &str| SPLIT.contains(&b) && ids.len() == there && only.is_none() && !kept.is_empty();
    let limits = ["class", "coach", "room", "hour"].into_iter().filter(|b| !from_kept(b)).filter_map(|b| limit(b, read_all, length)).collect();
    if by == "weekday" {
        groups.extend(by_weekday.into_iter().map(|(n, g)| Group { key: Some(n.to_string()), ..g }));
    } else if by != "club" {
        let (from_sums, from_classes) = if from_kept(by) { (&kept[..], &counted) } else { (&[][..], &days) };
        if from_sums.is_empty() && read_all > most(by) {
            return Err(Error::invalid("scope", "These are too many classes to split this way. Choose one club or a shorter time."));
        }
        groups = sqlx::query_as(sqlx::AssertSqlSafe(split(key, by)))
            .bind(&ids)
            .bind(from_classes)
            .bind(from)
            .bind(by)
            .bind(from_sums)
            .bind(alone.0)
            .bind(alone.1)
            .fetch_all(&mut *tx)
            .await?;
    }

    let known: BTreeMap<String, (String, Option<String>)> = match names(by) {
        None => BTreeMap::new(),
        Some(sql) => {
            let keys: Vec<&str> = groups.iter().filter_map(|g| g.key.as_deref()).collect();
            let named: Vec<(String, String, Option<String>)> = sqlx::query_as(sql).bind(keys).fetch_all(&mut *tx).await?;
            named.into_iter().map(|(id, name, club)| (id, (name, club))).collect()
        }
    };
    tx.commit().await?;

    let mut rows: Vec<ReportAttendedRow> = groups
        .into_iter()
        .map(|g| {
            let sums = g.sums();
            let (name, club_name) = match (&g.key, by) {
                (None, "coach") => ("No coach".into(), None),
                (None, _) => ("No room".into(), None),
                (Some(hour), "hour") => (format!("{hour}:00"), None),
                (Some(day), "weekday") => (day.parse().ok().and_then(|n: usize| WEEKDAYS.get(n.wrapping_sub(1))).copied().unwrap_or_default().into(), None),
                (Some(id), _) => known.get(id).cloned().unwrap_or_default(),
            };
            ReportAttendedRow { id: g.key.unwrap_or_else(|| "none".into()), name, club_name, sums }
        })
        .collect();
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
        limits,
    }))
}

fn most(by: &str) -> i64 {
    if by == "coach" { MOST_LED } else { MOST_READ }
}

/// The days a split can show, when the clubs have as many classes on other days as in this span.
fn limit(by: &str, read: i64, length: i64) -> Option<ReportSplitLimit> {
    let days = most(by) * length / read.max(1);
    let days = if days >= 7 { days / 7 * 7 } else { days.max(1) };
    // What this span shows is never said to be too long.
    let days = if read <= most(by) { days.max(length) } else { days };
    (days < 364).then(|| ReportSplitLimit { by: by.into(), days })
}
