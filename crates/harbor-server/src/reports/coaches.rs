use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::overview::percent;
use super::span::Span;
use super::{hours, moment, reaches, scope};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};
use crate::schedule::instructors::{MINUTES, PAY};

const MOST_ROWS: usize = 5_000;
/// The most days of a club that are read for an answer: a week at 250 clubs, a year at one.
const MOST_DAYS: i64 = 1_750;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportCoachesAsked {
    /// `club:<id>` for one club, `region:<id>` or `set:<id>` for those in it. Left out is every club where you may see reports or change the schedule.
    pub scope: Option<String>,
    /// The first day. Left out it is as many days as `days` says.
    pub from: Option<NaiveDate>,
    /// 1 to 364 days up to `to`. Left out is 28, or as many as `most_days` allows.
    pub days: Option<i64>,
    /// The last day. Left out is the last one that is over at all of these clubs.
    pub to: Option<NaiveDate>,
    /// `coach` or `club`. Left out is `coach`.
    pub by: Option<String>,
    /// `before` is the span before, moved by whole weeks, and `year` is 52 weeks earlier. Left out is `before`.
    pub against: Option<String>,
    /// Words that the name has to contain.
    pub search: Option<String>,
    /// `name`, `led`, `assisted`, `covered`, `minutes`, `cover_asked`, `cover_found`, `no_rate` or `change`, with `-` before it for the largest first. Left out is `name`.
    pub sort: Option<String>,
}

/// What coaches taught in a span: classes, courses and appointments that were held and are over.
#[derive(Serialize, ToSchema)]
pub struct ReportCoaches {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub before_from: NaiveDate,
    pub before_to: NaiveDate,
    pub as_of: DateTime<Utc>,
    /// How many clubs it counts.
    pub clubs: i64,
    /// How many of them had classes in the first week of the span before, so that they can be compared with it.
    pub clubs_compared: i64,
    pub total: ReportTaught,
    /// Up to 5,000 of them.
    pub rows: Vec<ReportTaughtRow>,
    pub found: i64,
    /// How many days can be asked for at once at these clubs, when it is less than a year.
    pub most_days: Option<i64>,
}

/// A class with two coaches counts once for each of them.
#[derive(Serialize, ToSchema, Default)]
pub struct ReportTaught {
    pub led: i64,
    pub assisted: i64,
    /// Classes taken over from somebody else.
    pub covered: i64,
    /// The length of all of these together. It is not the time somebody worked: Harbor knows only what is in the schedule.
    pub minutes: i64,
    /// Those of `minutes` at clubs that can be compared.
    pub now: i64,
    /// The minutes at these clubs in the span before. Null when none can be compared.
    pub before: Option<i64>,
    /// The change in percent. Null when the earlier number is under 50, where a percentage says nothing.
    pub percent: Option<f64>,
    /// How often somebody asked for cover in this span, without those who took it back.
    pub cover_asked: i64,
    /// How often somebody took such a class over.
    pub cover_found: i64,
    /// Classes for which no rate was set on their day. They are not in `pay`.
    pub no_rate: i64,
    /// What the classes come to, each at the rate of its day, for each currency.
    pub pay: Vec<ReportPay>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportPay {
    pub currency: String,
    pub amount_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ReportTaughtRow {
    /// The coach or the club.
    pub id: Uuid,
    pub name: String,
    pub sums: ReportTaught,
}

/// One coach at one club, in one currency.
#[derive(FromRow)]
struct Group {
    club_id: Uuid,
    instructor_id: Uuid,
    currency: Option<String>,
    led: i64,
    assisted: i64,
    covered: i64,
    minutes: i64,
    before: i64,
    no_rate: i64,
    pay: i64,
    first_before: Option<NaiveDate>,
}

/// $1 are the clubs, $2 and $3 the first and the last day, $4 how many days back the span before is.
fn taught() -> String {
    format!(
        "WITH t AS (SELECT s.club_id, st.instructor_id, s.on_date, s.on_date >= $2 AS now, st.role, st.pay_currency, st.pay_basis, m.minutes, {PAY} AS pay
             FROM bookings.session s JOIN bookings.session_staff st ON st.session_id = s.id AND st.removed_at IS NULL {MINUTES}
             WHERE s.club_id = ANY($1) AND s.state = 'published' AND s.ends_at <= now() AND NOT bookings.is_away(st.instructor_id, s.starts_at, s.ends_at)
               AND (s.on_date BETWEEN $2 AND $3 OR s.on_date BETWEEN $2::date - $4::int AND $3::date - $4::int))
         SELECT club_id, instructor_id, pay_currency::text AS currency, count(*) FILTER (WHERE now AND role = 'lead') AS led, count(*) FILTER (WHERE now AND role = 'assistant') AS assisted,
           count(*) FILTER (WHERE now AND role = 'cover') AS covered, coalesce(sum(minutes) FILTER (WHERE now), 0)::bigint AS minutes,
           coalesce(sum(minutes) FILTER (WHERE NOT now), 0)::bigint AS before, count(*) FILTER (WHERE now AND pay_basis IS NULL) AS no_rate,
           coalesce(sum(pay) FILTER (WHERE now), 0)::bigint AS pay, min(on_date) FILTER (WHERE NOT now) AS first_before
         FROM t GROUP BY 1, 2, 3"
    )
}

/// Cover that was asked for, for whoever was to teach the class.
const COVER: &str = "SELECT s.club_id, st.instructor_id, count(*), count(*) FILTER (WHERE r.state = 'taken')
  FROM bookings.session s JOIN bookings.cover_request r ON r.session_id = s.id AND r.state <> 'withdrawn' JOIN bookings.session_staff st ON st.id = r.staff_id
  WHERE s.club_id = ANY($1) AND s.state = 'published' AND s.ends_at <= now() AND s.on_date BETWEEN $2 AND $3 GROUP BY 1, 2";

impl ReportTaught {
    fn add(&mut self, g: &Group, compared: bool) {
        self.led += g.led;
        self.assisted += g.assisted;
        self.covered += g.covered;
        self.minutes += g.minutes;
        self.no_rate += g.no_rate;
        if let Some(currency) = g.currency.as_ref().filter(|_| g.pay != 0) {
            match self.pay.iter_mut().find(|p| p.currency == *currency) {
                Some(p) => p.amount_minor += g.pay,
                None => self.pay.push(ReportPay { currency: currency.clone(), amount_minor: g.pay }),
            }
            self.pay.sort_by(|a, b| a.currency.cmp(&b.currency));
        }
        if compared {
            self.now += g.minutes;
            let before = self.before.get_or_insert_default();
            *before += g.before;
            self.percent = percent(self.now, *before);
        }
    }

    fn nothing(&self) -> bool {
        [self.led, self.assisted, self.covered, self.before.unwrap_or(0), self.cover_asked].iter().all(|n| *n == 0)
    }
}

const SORTS: [&str; 9] = ["name", "led", "assisted", "covered", "minutes", "cover_asked", "cover_found", "no_rate", "change"];

fn order(rows: &mut [ReportTaughtRow], sort: &str) {
    let (sort, down) = sort.strip_prefix('-').map_or((sort, false), |s| (s, true));
    rows.sort_by_cached_key(|r| (r.name.to_lowercase(), r.id));
    if sort == "name" {
        if down {
            rows.reverse();
        }
        return;
    }
    let of = |r: &ReportTaughtRow| {
        let s = &r.sums;
        match sort {
            "led" => Some(s.led),
            "assisted" => Some(s.assisted),
            "covered" => Some(s.covered),
            "minutes" => Some(s.minutes),
            "cover_asked" => Some(s.cover_asked),
            "cover_found" => Some(s.cover_found),
            "no_rate" => Some(s.no_rate),
            _ => s.before.map(|b| s.now - b),
        }
    };
    rows.sort_by(|a, b| match (of(a), of(b)) {
        (Some(x), Some(y)) if down => y.cmp(&x),
        (Some(x), Some(y)) => x.cmp(&y),
        (x, y) => x.is_none().cmp(&y.is_none()),
    });
}

/// What each coach taught in a span, their hours in class, their pay and their cover, against the span before or a year before.
#[utoipa::path(get, path = "/v1/reports/coaches", operation_id = "readReportCoaches", tag = "Reports", params(ReportCoachesAsked),
    responses((status = 200, body = ReportCoaches), (status = 422, body = crate::error::Problem)))]
pub async fn report_coaches(State(app): State<App>, caller: Caller, Query(q): Query<ReportCoachesAsked>) -> Result<Json<ReportCoaches>> {
    let by = q.by.as_deref().unwrap_or("coach");
    if !["coach", "club"].contains(&by) {
        return Err(Error::invalid("by", "Choose coach or club."));
    }
    let sort = q.sort.as_deref().unwrap_or("name");
    if !SORTS.contains(&sort.strip_prefix('-').unwrap_or(sort)) {
        return Err(Error::invalid("sort", "It cannot be sorted by this."));
    }
    let reach = hours(&caller)?;
    let mut tx = moment(&app).await?;
    let only = scope(&mut tx, q.scope.as_deref(), |club| reaches(&reach, club)).await?;
    let clubs: Vec<(Uuid, String, NaiveDate)> =
        sqlx::query_as("SELECT id, name, platform.local(now(), zone_moments, zone_offsets)::date FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)")
            .bind(only)
            .fetch_all(&mut *tx)
            .await?;
    let clubs: Vec<_> = clubs.into_iter().filter(|(id, ..)| reaches(&reach, *id)).collect();
    let ids: Vec<Uuid> = clubs.iter().map(|c| c.0).collect();
    let most = MOST_DAYS / (ids.len() as i64).max(1);
    let most = if most >= 7 { most / 7 * 7 } else { most.max(1) };
    let days = q.days.unwrap_or(most.min(28));
    let Span { from, to, back } = Span::new(clubs.iter().map(|c| c.2).min(), q.from, Some(days), q.to, q.against.as_deref())?;
    if (to - from).num_days() + 1 > most {
        return Err(Error::invalid("scope", "These are too many classes to show each coach. Choose one club or a shorter time."));
    }
    let earlier = Days::new(back as u64);
    let groups: Vec<Group> = sqlx::query_as(sqlx::AssertSqlSafe(taught())).bind(&ids).bind(from).bind(to).bind(back as i32).fetch_all(&mut *tx).await?;
    let cover: Vec<(Uuid, Uuid, i64, i64)> = sqlx::query_as(COVER).bind(&ids).bind(from).bind(to).fetch_all(&mut *tx).await?;
    let names: HashMap<Uuid, String> = if by == "club" {
        clubs.iter().map(|c| (c.0, c.1.clone())).collect()
    } else {
        let who: Vec<Uuid> = groups.iter().map(|g| g.instructor_id).chain(cover.iter().map(|c| c.1)).collect();
        let named: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM bookings.instructor WHERE id = ANY($1)").bind(who).fetch_all(&mut *tx).await?;
        named.into_iter().collect()
    };
    tx.commit().await?;

    // A club that began in the middle of the span before would seem to have grown.
    let first_week = from - earlier + Days::new(6);
    let compared: HashSet<Uuid> = groups.iter().filter(|g| g.first_before.is_some_and(|d| d <= first_week)).map(|g| g.club_id).collect();
    let mut total = ReportTaught::default();
    let mut sums: BTreeMap<Uuid, ReportTaught> = BTreeMap::new();
    let key = |club: Uuid, coach: Uuid| if by == "club" { club } else { coach };
    for g in &groups {
        let compared = compared.contains(&g.club_id);
        total.add(g, compared);
        sums.entry(key(g.club_id, g.instructor_id)).or_default().add(g, compared);
    }
    for (club, coach, asked, taken) in cover {
        for s in [&mut total, sums.entry(key(club, coach)).or_default()] {
            s.cover_asked += asked;
            s.cover_found += taken;
        }
    }
    let words: Vec<String> = q.search.unwrap_or_default().to_lowercase().split_whitespace().map(Into::into).collect();
    let mut rows: Vec<ReportTaughtRow> = sums
        .into_iter()
        .filter(|(_, sums)| !sums.nothing())
        .map(|(id, sums)| ReportTaughtRow { id, name: names.get(&id).cloned().unwrap_or_default(), sums })
        .filter(|r| words.iter().all(|w| r.name.to_lowercase().contains(w)))
        .collect();
    order(&mut rows, sort);
    let found = rows.len() as i64;
    rows.truncate(MOST_ROWS);
    Ok(Json(ReportCoaches {
        from,
        to,
        before_from: from - earlier,
        before_to: to - earlier,
        as_of: Utc::now(),
        clubs: ids.len() as i64,
        clubs_compared: compared.len() as i64,
        total,
        rows,
        found,
        most_days: (most < 364).then_some(most),
    }))
}
