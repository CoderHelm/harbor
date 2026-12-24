use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Days, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::numbers::{ATTENDANCE, JOINED};
use super::{Number, Reach, moment, reaches, scope, seen};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};

/// The same weekday a year before.
const YEAR: u64 = 364;
/// How many weeks back are looked at to say what is unusual, and the fewest that say anything.
const WEEKS: u64 = 52;
const ENOUGH: usize = 26;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportAsked {
    /// `club:<id>` for one club. Left out is every club you may see.
    pub scope: Option<String>,
    /// The day to look at, at each club by its own clock. Left out is the last day that is over at all of them.
    pub day: Option<NaiveDate>,
    /// What a year before is: `weekday`, the same day of the week 364 days before, or `date`, the same date.
    pub year: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportUnusualAsked {
    /// `club:<id>` for one club. Left out is every club you may see.
    pub scope: Option<String>,
    /// The day to look at. Left out is the last day that is over at all of them.
    pub day: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportOverview {
    pub day: NaiveDate,
    pub week_before: NaiveDate,
    pub year_before: NaiveDate,
    /// When this was counted. A change made later changes the numbers of its day.
    pub as_of: DateTime<Utc>,
    /// The numbers of all these clubs together.
    pub numbers: Vec<ReportFigure>,
    pub clubs: Vec<ReportClub>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportClub {
    pub id: Uuid,
    pub name: String,
    pub country: String,
    /// False while the day goes on there. It is not compared until it is over.
    pub day_over: bool,
    /// Without the numbers you may not see at this club.
    pub numbers: Vec<ReportFigure>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportFigure {
    /// The number this is. `GET /v1/reports` says what it means.
    pub code: &'static str,
    pub value: i64,
    /// How many clubs it counts.
    pub clubs: i64,
    /// What comes with it, by code.
    pub also: BTreeMap<&'static str, i64>,
    pub week: ReportCompared,
    pub year: ReportCompared,
}

/// A number that lies further from the middle of the same weekdays of the twelve months before than any of them did.
#[derive(Serialize, ToSchema)]
pub struct ReportUnusual {
    /// The number this is.
    pub code: &'static str,
    /// Null for all the clubs together.
    pub club_id: Option<Uuid>,
    /// `high` or `low`.
    pub unusual: &'static str,
}

/// A number beside the one of an earlier day. Only clubs that have both days are in it.
#[derive(Serialize, ToSchema, Clone, Debug, PartialEq)]
pub struct ReportCompared {
    pub on: NaiveDate,
    /// The number of the clubs that are compared. It is less than `value` when some are left out.
    pub now: i64,
    /// Null when no club can be compared.
    pub before: Option<i64>,
    /// The change in percent. Null when the earlier number is under 50, where a percentage says nothing.
    pub percent: Option<f64>,
    pub clubs: i64,
    /// Why a club is left out: `day_not_over`, `before_harbor`, `closed`, `closed_then` or `no_classes`. For several clubs, only when none can be compared.
    pub why: Option<&'static str>,
}

#[derive(FromRow)]
struct Club {
    id: Uuid,
    name: String,
    country: String,
    state: String,
    today: NaiveDate,
    /// The day it came into this Harbor.
    since: NaiveDate,
    first_joined: Option<NaiveDate>,
    first_class: Option<NaiveDate>,
}

/// One number at one club on one day.
#[derive(Default, Clone)]
struct Tally {
    value: i64,
    parts: Vec<i64>,
}

impl Tally {
    fn add(&mut self, other: &Tally) {
        self.value += other.value;
        self.parts.resize(self.parts.len().max(other.parts.len()), 0);
        for (sum, part) in self.parts.iter_mut().zip(&other.parts) {
            *sum += part;
        }
    }
}

type Tallies = HashMap<(Uuid, NaiveDate), Tally>;

async fn count(db: &mut PgConnection, number: &Number, clubs: &[Uuid], days: &[NaiveDate]) -> Result<Tallies> {
    // The parts are added up one by one, as an array cannot be.
    let parts: String = (1..=number.also.len()).map(|n| format!("sum(parts[{n}])::bigint")).collect::<Vec<_>>().join(", ");
    let sql = format!("SELECT club_id, day, sum(value)::bigint, ARRAY[{parts}]::bigint[] FROM ({}) x GROUP BY club_id, day", number.counted);
    let rows: Vec<(Uuid, NaiveDate, i64, Vec<i64>)> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(clubs).bind(days).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(club, day, value, parts)| ((club, day), Tally { value, parts })).collect())
}

/// The same from the sums that are kept. A day that has none at one of the clubs,
/// or changed since, is counted from its source.
async fn kept(db: &mut PgConnection, number: &Number, clubs: &[Uuid], days: &[NaiveDate]) -> Result<Tallies> {
    let rows: Vec<(Uuid, NaiveDate, i64, i64)> = sqlx::query_as(
        "SELECT club_id, on_date, value, things FROM platform.report_day r WHERE number = $1 AND on_date = ANY($2) AND club_id = ANY($3)
           AND NOT EXISTS (SELECT 1 FROM platform.report_day_changed c WHERE c.number = r.number AND c.on_date = r.on_date
             AND (c.club_id IS NULL OR c.club_id = r.club_id))",
    )
    .bind(number.code)
    .bind(days)
    .bind(clubs)
    .fetch_all(&mut *db)
    .await?;
    let mut known: HashMap<NaiveDate, usize> = HashMap::new();
    rows.iter().for_each(|(_, day, ..)| *known.entry(*day).or_default() += 1);
    let missing: Vec<NaiveDate> = days.iter().copied().filter(|d| known.get(d) != Some(&clubs.len())).collect();
    let mut all = if missing.is_empty() { Tallies::new() } else { count(db, number, clubs, &missing).await? };
    let whole = rows.into_iter().filter(|(_, day, _, things)| *things > 0 && !missing.contains(day));
    all.extend(whole.map(|(club, day, value, _)| ((club, day), Tally { value, parts: vec![] })));
    Ok(all)
}

/// The days on which a club was closed, as its own page of hours said on that day.
async fn closed(db: &mut PgConnection, clubs: &[Uuid], days: &[NaiveDate]) -> Result<Vec<(Uuid, NaiveDate)>> {
    Ok(sqlx::query_as(
        "SELECT DISTINCT c.id, d.day FROM unnest($1::uuid[]) c (id) CROSS JOIN unnest($2::date[]) d (day)
         CROSS JOIN LATERAL (SELECT DISTINCT ON (item_id) body, retires, clubs FROM catalog.standing_version WHERE kind = 'club_details'
           ORDER BY item_id, (starts_on IS NULL OR starts_on <= d.day) DESC, starts_on DESC NULLS LAST, number DESC) v
         CROSS JOIN LATERAL (SELECT o ->> 'closed' = 'true' AS closed FROM jsonb_array_elements(coalesce(v.body -> 'other_days', '[]')) o WHERE o ->> 'on' = d.day::text
           UNION ALL SELECT NOT EXISTS (SELECT 1 FROM jsonb_array_elements(v.body -> 'hours') h WHERE h -> 'days' ? to_char(d.day, 'dy'))
             WHERE jsonb_array_length(coalesce(v.body -> 'hours', '[]')) > 0
               AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements(coalesce(v.body -> 'other_days', '[]')) o WHERE o ->> 'on' = d.day::text)) said
         WHERE NOT v.retires AND c.id = ANY(v.clubs) AND said.closed",
    )
    .bind(clubs)
    .bind(days)
    .fetch_all(db)
    .await?)
}

/// What is known about one number at the clubs it is asked for.
struct Known<'a> {
    number: &'static Number,
    tallies: Tallies,
    closed: &'a [(Uuid, NaiveDate)],
}

impl Known<'_> {
    fn at(&self, club: Uuid, day: NaiveDate) -> Tally {
        self.tallies.get(&(club, day)).cloned().unwrap_or_else(|| Tally { value: 0, parts: vec![0; self.number.also.len()] })
    }

    /// The first day a club has this number for.
    fn first(&self, club: &Club) -> Option<NaiveDate> {
        match self.number.code {
            JOINED => club.first_joined,
            ATTENDANCE => club.first_class,
            _ => Some(club.since),
        }
    }

    fn since(&self, club: &Club, day: NaiveDate) -> bool {
        self.first(club).is_some_and(|first| first <= day)
    }

    /// Why this club cannot be compared with that day, if it cannot.
    fn why_not(&self, club: &Club, day: NaiveDate, before: NaiveDate) -> Option<&'static str> {
        let shut = |on: NaiveDate| self.closed.contains(&(club.id, on));
        if club.today <= day {
            Some("day_not_over")
        } else if shut(day) {
            Some("closed")
        } else if !self.since(club, before) {
            Some("before_harbor")
        } else if shut(before) {
            Some("closed_then")
        } else if self.number.code == ATTENDANCE && (!self.tallies.contains_key(&(club.id, day)) || !self.tallies.contains_key(&(club.id, before))) {
            Some("no_classes")
        } else {
            None
        }
    }

    fn compare(&self, clubs: &[&Club], day: NaiveDate, on: NaiveDate) -> ReportCompared {
        let left_out: Vec<_> = clubs.iter().map(|c| self.why_not(c, day, on)).collect();
        let both: Vec<&Club> = clubs.iter().zip(&left_out).filter(|(_, why)| why.is_none()).map(|(c, _)| *c).collect();
        let sum = |on: NaiveDate| both.iter().map(|c| self.at(c.id, on).value).sum::<i64>();
        let (now, before) = (sum(day), (!both.is_empty()).then(|| sum(on)));
        let why = if both.is_empty() { left_out.into_iter().flatten().next() } else { None };
        ReportCompared { on, now, before, percent: before.and_then(|b| percent(now, b)), clubs: both.len() as i64, why }
    }

    /// Only over clubs that have the same past, so a new club does not make a day unusual.
    fn unusual(&self, clubs: &[&Club], day: NaiveDate) -> Option<&'static str> {
        let half = day - Days::new(7 * ENOUGH as u64);
        let old: Vec<&Club> = clubs.iter().copied().filter(|c| c.today > day && self.since(c, half) && !self.closed.contains(&(c.id, day))).collect();
        let begun = old.iter().filter_map(|c| self.first(c)).max()?;
        let has = |on: NaiveDate| self.number.code != ATTENDANCE || old.iter().any(|c| self.tallies.contains_key(&(c.id, on)));
        let sum = |on: NaiveDate| old.iter().map(|c| self.at(c.id, on).value).sum::<i64>();
        let past: Vec<i64> = (1..=WEEKS).map(|n| day - Days::new(7 * n)).filter(|on| *on >= begun && has(*on)).map(sum).collect();
        if has(day) { unusual(sum(day), past) } else { None }
    }

    fn figure(&self, clubs: &[&Club], day: NaiveDate, week: NaiveDate, year: NaiveDate) -> ReportFigure {
        let mut all = Tally { value: 0, parts: vec![0; self.number.also.len()] };
        for club in clubs {
            all.add(&self.at(club.id, day));
        }
        ReportFigure {
            code: self.number.code,
            value: all.value,
            clubs: clubs.len() as i64,
            also: self.number.also.iter().map(|a| a.code).zip(all.parts).collect(),
            week: self.compare(clubs, day, week),
            year: self.compare(clubs, day, year),
        }
    }
}

/// To one place after the point.
pub(super) fn percent(now: i64, before: i64) -> Option<f64> {
    (before >= 50).then(|| ((now - before) as f64 * 1000.0 / before as f64).round() / 10.0)
}

/// Further from the middle of what was before than the furthest of it. A few more or less are never called unusual.
fn unusual(now: i64, mut past: Vec<i64>) -> Option<&'static str> {
    if past.len() < ENOUGH {
        return None;
    }
    past.sort_unstable();
    let middle = past[past.len() / 2];
    let furthest = past.iter().map(|p| (p - middle).abs()).max().unwrap_or(0);
    let off = now - middle;
    (off.abs() > furthest.max(4)).then_some(if off > 0 { "high" } else { "low" })
}

/// The clubs somebody asked about, and the day.
struct Asked {
    seen: Vec<(&'static Number, Reach)>,
    clubs: Vec<Club>,
    day: NaiveDate,
}

impl Asked {
    async fn read(tx: &mut PgConnection, caller: &Caller, wanted: Option<&str>, day: Option<NaiveDate>) -> Result<Self> {
        let seen = seen(caller)?;
        let sees = |club: Uuid| seen.iter().any(|(_, reach)| reaches(reach, club));
        let only = scope(tx, wanted, sees).await?;
        let mut clubs: Vec<Club> = sqlx::query_as(
            "SELECT c.id, c.name, c.country::text AS country, c.state, (now() AT TIME ZONE c.time_zone)::date AS today, (c.created_at AT TIME ZONE c.time_zone)::date AS since,
               (SELECT min(starts_on) FROM memberships.membership WHERE club_id = c.id AND void_from IS NULL) AS first_joined,
               (SELECT min(on_date) FROM bookings.session WHERE club_id = c.id) AS first_class
             FROM platform.club c WHERE $1::uuid IS NULL OR c.id = $1 ORDER BY lower(c.name), c.id",
        )
        .bind(only)
        .fetch_all(tx)
        .await?;
        clubs.retain(|c| sees(c.id));
        let latest = clubs.iter().map(|c| c.today).max().unwrap_or_else(|| Utc::now().date_naive());
        let day = day.unwrap_or_else(|| clubs.iter().map(|c| c.today).min().unwrap_or(latest) - Days::new(1));
        if day > latest {
            return Err(Error::invalid("day", "This day has not begun. Choose today or an earlier one."));
        }
        // Far enough from the first day a date can have to look a year back.
        if day < NaiveDate::from_ymd_opt(1900, 1, 1).unwrap_or_default() {
            return Err(Error::invalid("day", "Choose a later day."));
        }
        Ok(Self { seen, clubs, day })
    }

    async fn closed(&self, tx: &mut PgConnection, days: &[NaiveDate]) -> Result<Vec<(Uuid, NaiveDate)>> {
        closed(tx, &self.clubs.iter().map(|c| c.id).collect::<Vec<_>>(), days).await
    }

    /// Each number, with the clubs it counts.
    async fn count<'a>(
        &self,
        tx: &mut PgConnection,
        days: &[NaiveDate],
        closed: &'a [(Uuid, NaiveDate)],
        from_sums: bool,
    ) -> Result<Vec<(Known<'a>, Vec<&Club>)>> {
        let mut all = Vec::new();
        for (number, reach) in &self.seen {
            let at: Vec<&Club> = self.clubs.iter().filter(|c| reaches(reach, c.id)).collect();
            if !at.is_empty() {
                let ids: Vec<Uuid> = at.iter().map(|c| c.id).collect();
                let tallies = if from_sums { kept(tx, number, &ids, days).await? } else { count(tx, number, &ids, days).await? };
                all.push((Known { number, tallies, closed }, at));
            }
        }
        Ok(all)
    }
}

/// How a day went, over all your clubs and at each of them, against the same weekday a week and a year before.
#[utoipa::path(get, path = "/v1/reports/overview", operation_id = "readReportOverview", tag = "Reports", params(ReportAsked),
    responses((status = 200, body = ReportOverview), (status = 422, body = crate::error::Problem)))]
pub async fn report_overview(State(app): State<App>, caller: Caller, Query(q): Query<ReportAsked>) -> Result<Json<ReportOverview>> {
    let mut tx = moment(&app).await?;
    let asked = Asked::read(&mut tx, &caller, q.scope.as_deref(), q.day).await?;
    let day = asked.day;
    let week = day - Days::new(7);
    let year = match q.year.as_deref() {
        None | Some("weekday") => day - Days::new(YEAR),
        Some("date") => day - Months::new(12),
        Some(_) => return Err(Error::invalid("year", "Choose weekday or date.")),
    };
    let closed = asked.closed(&mut tx, &[day, week, year]).await?;
    let known = asked.count(&mut tx, &[day, week, year], &closed, false).await?;
    tx.commit().await?;
    let numbers = known.iter().map(|(k, at)| k.figure(at, day, week, year)).collect();
    let clubs = asked
        .clubs
        .iter()
        .filter_map(|club| {
            let numbers: Vec<ReportFigure> =
                known.iter().filter(|(_, at)| at.iter().any(|c| c.id == club.id)).map(|(k, _)| k.figure(&[club], day, week, year)).collect();
            // One that is closed for good or not open yet stands there only while it has something to say.
            let says = |f: &ReportFigure| f.value > 0 || f.week.before.unwrap_or(0) > 0 || f.year.before.unwrap_or(0) > 0;
            (club.state == "open" || numbers.iter().any(says)).then(|| ReportClub {
                id: club.id,
                name: club.name.clone(),
                country: club.country.clone(),
                day_over: club.today > day,
                numbers,
            })
        })
        .collect();
    Ok(Json(ReportOverview { day, week_before: week, year_before: year, as_of: Utc::now(), numbers, clubs }))
}

/// Which numbers of a day are unusual, over all your clubs and at each of them. It looks at a whole year, so it is asked for after the overview.
#[utoipa::path(get, path = "/v1/reports/unusual", operation_id = "listReportUnusual", tag = "Reports", params(ReportUnusualAsked),
    responses((status = 200, body = [ReportUnusual]), (status = 422, body = crate::error::Problem)))]
pub async fn report_unusual(State(app): State<App>, caller: Caller, Query(q): Query<ReportUnusualAsked>) -> Result<Json<Vec<ReportUnusual>>> {
    let mut tx = moment(&app).await?;
    let asked = Asked::read(&mut tx, &caller, q.scope.as_deref(), q.day).await?;
    let days: Vec<NaiveDate> = (0..=WEEKS).map(|n| asked.day - Days::new(7 * n)).collect();
    let closed = asked.closed(&mut tx, &[asked.day]).await?;
    let known = asked.count(&mut tx, &days, &closed, true).await?;
    tx.commit().await?;
    let mut all = Vec::new();
    for (k, at) in &known {
        let code = k.number.code;
        all.extend(k.unusual(at, asked.day).map(|unusual| ReportUnusual { code, club_id: None, unusual }));
        all.extend(at.iter().filter_map(|c| Some(ReportUnusual { code, club_id: Some(c.id), unusual: k.unusual(&[c], asked.day)? })));
    }
    Ok(Json(all))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_number_has_no_percentage() {
        assert_eq!((percent(2, 1), percent(60, 49), percent(0, 0)), (None, None, None));
        assert_eq!((percent(60, 50), percent(188, 164), percent(0, 50)), (Some(20.0), Some(14.6), Some(-100.0)));
    }

    #[test]
    fn unusual_is_outside_of_all_that_was_before() {
        let year = |from: i64, to: i64| (0..52).map(|n| if n % 2 == 0 { from } else { to }).collect::<Vec<_>>();
        assert_eq!(unusual(120, year(90, 110)), None);
        assert_eq!(unusual(131, year(90, 110)), Some("high"));
        assert_eq!(unusual(80, year(90, 110)), Some("low"));
        assert_eq!(unusual(500, vec![100; 25]), None, "less than half a year says nothing");
        assert_eq!(unusual(1, vec![0; 52]), None);
        assert_eq!(unusual(5, vec![0; 52]), Some("high"));
    }
}
