use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::overview::percent;
use super::span::Span;
use super::{may, moment, reaches, scope};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportMembersAsked {
    /// `club:<id>` for one club, `region:<id>` or `set:<id>` for those in it. Left out is every club you may see.
    pub scope: Option<String>,
    /// The first day. Left out it follows from `days`.
    pub from: Option<NaiveDate>,
    /// How many days up to the last one, when `from` is left out. Left out is 28.
    pub days: Option<i64>,
    /// The last day. Left out is the last one that is over at all of these clubs, and it cannot be later.
    pub to: Option<NaiveDate>,
    /// `plan` or `club`. Left out is `plan`.
    pub by: Option<String>,
    /// `before`, as many whole weeks back as the span needs, or `year`, 52 weeks back. Left out is `before`.
    pub against: Option<String>,
    /// Only rows whose name has these words.
    pub search: Option<String>,
    /// `name`, `members`, `joined`, `left`, `moved`, `frozen`, `leaving` or `change`. With `-` in front, the largest first. Left out is `-members`.
    pub sort: Option<String>,
}

/// The memberships of a span. A membership that covers a family counts once.
#[derive(Serialize, ToSchema)]
pub struct ReportMembers {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub before_from: NaiveDate,
    pub before_to: NaiveDate,
    pub as_of: DateTime<Utc>,
    /// How many clubs it counts.
    pub clubs: i64,
    /// How many of them had members at the end of the span before.
    pub clubs_compared: i64,
    pub total: ReportMemberSums,
    /// Every day of the span.
    pub days: Vec<ReportMembersDay>,
    pub rows: Vec<ReportMembersRow>,
}

/// `began` + `joined` - `left` + `moved` is `members`.
#[derive(Serialize, ToSchema, Default, Clone)]
pub struct ReportMemberSums {
    /// Memberships that were going on, frozen or not, before the first day.
    pub began: i64,
    /// Those that began in the span, at the club and on the plan where they began.
    pub joined: i64,
    /// Those whose last day was in the span. Going on at another club or on another plan is not leaving.
    pub left: i64,
    /// Those that came from another club or plan, less those that went to one.
    pub moved: i64,
    /// Memberships that went on after the last day, frozen or not.
    pub members: i64,
    /// Those of `members` that were frozen on the last day.
    pub frozen: i64,
    /// Those of `members` whose last day is known by now.
    pub leaving: i64,
    /// Against the span before, only at clubs that had members then. Null when there are none.
    pub against: Option<ReportMembersAgainst>,
}

#[derive(Serialize, ToSchema, Default, Clone)]
pub struct ReportMembersAgainst {
    pub members: ReportMembersChange,
    pub joined: ReportMembersChange,
    pub left: ReportMembersChange,
}

#[derive(Serialize, ToSchema, Default, Clone)]
pub struct ReportMembersChange {
    pub now: i64,
    pub before: i64,
    /// The change in percent. Null when the earlier number is under 50, where a percentage says nothing.
    pub percent: Option<f64>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportMembersDay {
    pub day: NaiveDate,
    pub joined: i64,
    pub left: i64,
    /// Those that came from a club that is not counted here, less those that went to one.
    pub moved: i64,
    /// Memberships that went on after this day.
    pub members: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ReportMembersRow {
    /// The plan or the club.
    pub id: Uuid,
    pub name: String,
    pub sums: ReportMemberSums,
}

/// The memberships that went to another club or plan after the earliest day that is asked for: only these stood somewhere else then.
/// Every other one is counted where it is now, in one pass over all of them.
const MOVED: &str = "moved AS MATERIALIZED (SELECT DISTINCT membership_id FROM memberships.membership_change
  WHERE kind IN ('transfer_club', 'change_plan') AND state = 'done' AND effective_on > $2::date - 1 - $4::int)";

/// Where a membership `m` stood on a day: before its first change after that day.
macro_rules! place {
    ($day:literal) => {
        concat!(
            "coalesce((SELECT (c.details ->> 'from_club')::uuid FROM memberships.membership_change c WHERE c.membership_id = mv.membership_id
                AND c.kind = 'transfer_club' AND c.state = 'done' AND c.effective_on > ",
            $day,
            " ORDER BY c.number LIMIT 1), m.club_id) AS club_id,
             coalesce((SELECT (c.details ->> 'from_plan')::uuid FROM memberships.membership_change c WHERE c.membership_id = mv.membership_id
                AND c.kind = 'change_plan' AND c.state = 'done' AND c.effective_on > ",
            $day,
            " ORDER BY c.number LIMIT 1), m.plan_id) AS plan_id"
        )
    };
}

/// What is counted of a membership `m`: its name, the day that says where it stood, and when it counts.
/// $2 and $3 are the first and the last day, $4 how many days back the span before is.
const COUNTED: [(&str, &str, &str); 8] = [
    ("began", "$2::date - 1", "m.starts_on < $2 AND (m.ends_on IS NULL OR m.ends_on >= $2)"),
    ("joined", "m.starts_on", "m.starts_on BETWEEN $2 AND $3"),
    ("ended", "m.ends_on", "m.ends_on BETWEEN $2 AND $3"),
    ("members", "$3::date", "m.starts_on <= $3 AND (m.ends_on IS NULL OR m.ends_on > $3)"),
    ("leaving", "$3::date", "m.starts_on <= $3 AND m.ends_on > $3"),
    ("members_before", "$3::date - $4::int", "m.starts_on <= $3::date - $4::int AND (m.ends_on IS NULL OR m.ends_on > $3::date - $4::int)"),
    ("joined_before", "m.starts_on", "m.starts_on BETWEEN $2::date - $4::int AND $3::date - $4::int"),
    ("ended_before", "m.ends_on", "m.ends_on BETWEEN $2::date - $4::int AND $3::date - $4::int"),
];

/// Every number for each club and plan.
fn counted() -> String {
    let names: Vec<&str> = COUNTED.iter().map(|(name, ..)| *name).collect();
    let here: Vec<String> = COUNTED.iter().map(|(name, _, when)| format!("count(*) FILTER (WHERE {when}) AS {name}")).collect();
    let points: Vec<String> = COUNTED.iter().map(|(name, day, when)| format!("('{name}', {day}, {when})")).collect();
    let there: Vec<String> = names.iter().map(|name| format!("count(*) FILTER (WHERE what = '{name}')")).collect();
    let all: Vec<String> = names.iter().map(|name| format!("sum({name})::bigint AS {name}")).collect();
    format!(
        "WITH {MOVED},
           x AS (SELECT m.club_id, m.plan_id, {} FROM memberships.membership m
               WHERE m.void_from IS NULL AND m.club_id = ANY($1) AND NOT EXISTS (SELECT 1 FROM moved WHERE membership_id = m.id) GROUP BY 1, 2
             UNION ALL SELECT at.club_id, at.plan_id, {} FROM moved mv JOIN memberships.membership m ON m.id = mv.membership_id AND m.void_from IS NULL
               CROSS JOIN LATERAL (VALUES {}) p (what, day, counts) CROSS JOIN LATERAL (SELECT {}) at
               WHERE p.counts AND at.club_id = ANY($1) GROUP BY 1, 2)
         SELECT club_id, plan_id, {} FROM x GROUP BY 1, 2",
        here.join(", "),
        there.join(", "),
        points.join(", "),
        place!("p.day"),
        all.join(", ")
    )
}

/// Who began, who left and who came from another club on each day, at the clubs $1. Whoever goes from one of them to another is out and in.
fn daily() -> String {
    let one = |day: &str, joined: i32, place: &str| {
        format!(
            "SELECT m.{day} AS day, {joined} AS joined, 1 - {joined} AS ended, 0 AS moved, {place} FROM memberships.membership m
             LEFT JOIN moved mv ON mv.membership_id = m.id WHERE m.void_from IS NULL AND m.{day} BETWEEN $2 AND $3"
        )
    };
    format!(
        "WITH {MOVED} SELECT day, sum(joined)::bigint, sum(ended)::bigint, sum(moved)::bigint FROM ({} UNION ALL {}
           UNION ALL SELECT e.day, 0, 0, way, {} FROM (SELECT DISTINCT membership_id, effective_on AS day FROM memberships.membership_change
               WHERE kind IN ('transfer_club', 'change_plan') AND state = 'done' AND effective_on BETWEEN $2 AND $3) e
             JOIN memberships.membership m ON m.id = e.membership_id AND m.void_from IS NULL AND m.starts_on < e.day AND (m.ends_on IS NULL OR m.ends_on >= e.day)
             JOIN moved mv ON mv.membership_id = m.id CROSS JOIN (VALUES (-1), (1)) w (way)) x
         WHERE club_id = ANY($1) GROUP BY day",
        one("starts_on", 1, place!("m.starts_on")),
        one("ends_on", 0, place!("m.ends_on")),
        // The day before it stood at the old one.
        place!("e.day - (way < 0)::int")
    )
}

/// Memberships frozen on the last day, where they stood then.
fn frozen() -> String {
    format!(
        "WITH {MOVED}, f AS (SELECT DISTINCT membership_id FROM memberships.membership_freeze WHERE starts_on <= $3 AND (ends_on IS NULL OR ends_on >= $3))
         SELECT club_id, plan_id, count(*) FROM (SELECT {} FROM f JOIN memberships.membership m ON m.id = f.membership_id AND m.void_from IS NULL
           AND m.starts_on <= $3 AND (m.ends_on IS NULL OR m.ends_on > $3) LEFT JOIN moved mv ON mv.membership_id = m.id) x
         WHERE club_id = ANY($1) GROUP BY 1, 2",
        place!("$3::date")
    )
}

/// The numbers of one plan at one club, and of whatever they are added up to.
#[derive(FromRow, Default, Clone)]
struct Group {
    club_id: Uuid,
    plan_id: Uuid,
    began: i64,
    joined: i64,
    ended: i64,
    members: i64,
    leaving: i64,
    members_before: i64,
    joined_before: i64,
    ended_before: i64,
}

impl ReportMemberSums {
    /// `compared` says that the club had members in the span before.
    fn add(&mut self, g: &Group, frozen: i64, compared: bool) {
        self.began += g.began;
        self.joined += g.joined;
        self.left += g.ended;
        self.moved += g.members - g.began - g.joined + g.ended;
        self.members += g.members;
        self.leaving += g.leaving;
        self.frozen += frozen;
        if compared {
            let a = self.against.get_or_insert_default();
            for (it, now, before) in
                [(&mut a.members, g.members, g.members_before), (&mut a.joined, g.joined, g.joined_before), (&mut a.left, g.ended, g.ended_before)]
            {
                it.now += now;
                it.before += before;
                it.percent = percent(it.now, it.before);
            }
        }
    }
}

const SORTS: [&str; 8] = ["name", "members", "joined", "left", "moved", "frozen", "leaving", "change"];

fn order(rows: &mut [ReportMembersRow], sort: &str) {
    let (sort, down) = sort.strip_prefix('-').map_or((sort, false), |s| (s, true));
    rows.sort_by_cached_key(|r| (r.name.to_lowercase(), r.id));
    if sort == "name" {
        if down {
            rows.reverse();
        }
        return;
    }
    let of = |r: &ReportMembersRow| {
        let s = &r.sums;
        Some(match sort {
            "joined" => s.joined,
            "left" => s.left,
            "moved" => s.moved,
            "frozen" => s.frozen,
            "leaving" => s.leaving,
            "change" => return s.against.as_ref().map(|a| a.members.now - a.members.before),
            _ => s.members,
        })
    };
    rows.sort_by(|a, b| match (of(a), of(b)) {
        (Some(x), Some(y)) if down => y.cmp(&x),
        (Some(x), Some(y)) => x.cmp(&y),
        (x, y) => x.is_none().cmp(&y.is_none()),
    });
}

/// How many members there were, who joined and who left in a span, by plan or club, against the span before or a year before.
#[utoipa::path(get, path = "/v1/reports/members", operation_id = "readReportMembers", tag = "Reports", params(ReportMembersAsked),
    responses((status = 200, body = ReportMembers), (status = 422, body = crate::error::Problem)))]
pub async fn report_members(State(app): State<App>, caller: Caller, Query(q): Query<ReportMembersAsked>) -> Result<Json<ReportMembers>> {
    let by = q.by.as_deref().unwrap_or("plan");
    if !["plan", "club"].contains(&by) {
        return Err(Error::invalid("by", "Choose plan or club."));
    }
    let sort = q.sort.as_deref().unwrap_or("-members");
    if !SORTS.contains(&sort.strip_prefix('-').unwrap_or(sort)) {
        return Err(Error::invalid("sort", "It cannot be sorted by this."));
    }
    let reach = may(&caller, "memberships.read")?;
    let mut tx = moment(&app).await?;
    let only = scope(&mut tx, q.scope.as_deref(), |club| reaches(&reach, club)).await?;
    let clubs: Vec<(Uuid, String, NaiveDate)> =
        sqlx::query_as("SELECT id, name, platform.local(now(), zone_moments, zone_offsets)::date FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)")
            .bind(only)
            .fetch_all(&mut *tx)
            .await?;
    let clubs: Vec<_> = clubs.into_iter().filter(|(id, ..)| reaches(&reach, *id)).collect();
    let Span { from, to, back } = Span::new(clubs.iter().map(|c| c.2).min(), q.from, q.days, q.to, q.against.as_deref())?;
    let ids: Vec<Uuid> = clubs.iter().map(|c| c.0).collect();

    let groups: Vec<Group> = sqlx::query_as(sqlx::AssertSqlSafe(counted())).bind(&ids).bind(from).bind(to).bind(back as i32).fetch_all(&mut *tx).await?;
    let frozen: Vec<(Uuid, Uuid, i64)> =
        sqlx::query_as(sqlx::AssertSqlSafe(frozen())).bind(&ids).bind(from).bind(to).bind(back as i32).fetch_all(&mut *tx).await?;
    let daily: Vec<(NaiveDate, i64, i64, i64)> =
        sqlx::query_as(sqlx::AssertSqlSafe(daily())).bind(&ids).bind(from).bind(to).bind(back as i32).fetch_all(&mut *tx).await?;
    let plans: Vec<(Uuid, String)> = match by {
        "plan" => {
            sqlx::query_as("SELECT id, name FROM catalog.plan WHERE id = ANY($1)")
                .bind(groups.iter().map(|g| g.plan_id).collect::<Vec<_>>())
                .fetch_all(&mut *tx)
                .await?
        }
        _ => vec![],
    };
    tx.commit().await?;

    let frozen: HashMap<(Uuid, Uuid), i64> = frozen.into_iter().map(|(club, plan, n)| ((club, plan), n)).collect();
    let mut had: HashMap<Uuid, i64> = HashMap::new();
    for g in &groups {
        *had.entry(g.club_id).or_default() += g.members_before;
    }
    let mut total = ReportMemberSums::default();
    let mut sums: BTreeMap<Uuid, ReportMemberSums> = BTreeMap::new();
    for g in &groups {
        let compared = had.get(&g.club_id).is_some_and(|n| *n > 0);
        let frozen = frozen.get(&(g.club_id, g.plan_id)).copied().unwrap_or(0);
        total.add(g, frozen, compared);
        sums.entry(if by == "plan" { g.plan_id } else { g.club_id }).or_default().add(g, frozen, compared);
    }
    let names: HashMap<Uuid, String> = if by == "plan" { plans.into_iter().collect() } else { clubs.iter().map(|c| (c.0, c.1.clone())).collect() };
    let words: Vec<String> = q.search.unwrap_or_default().to_lowercase().split_whitespace().map(Into::into).collect();
    let nothing = |s: &ReportMemberSums| {
        let before = s.against.as_ref().map_or(0, |a| a.members.before + a.joined.before + a.left.before);
        [s.began, s.joined, s.left, s.members, before].iter().all(|n| *n == 0)
    };
    let mut rows: Vec<ReportMembersRow> = sums
        .into_iter()
        .filter(|(_, sums)| !nothing(sums))
        .map(|(id, sums)| ReportMembersRow { id, name: names.get(&id).cloned().unwrap_or_default(), sums })
        .filter(|r| words.iter().all(|w| r.name.to_lowercase().contains(w)))
        .collect();
    order(&mut rows, sort);

    let daily: HashMap<NaiveDate, (i64, i64, i64)> = daily.into_iter().map(|(day, joined, left, moved)| (day, (joined, left, moved))).collect();
    // Backwards from the number that was counted at the end.
    let mut members = total.members;
    let mut days: Vec<ReportMembersDay> = from
        .iter_days()
        .take_while(|d| *d <= to)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|day| {
            let (joined, left, moved) = daily.get(&day).copied().unwrap_or_default();
            let on = ReportMembersDay { day, joined, left, moved, members };
            members += left - joined - moved;
            on
        })
        .collect();
    days.reverse();
    Ok(Json(ReportMembers {
        from,
        to,
        before_from: from - Days::new(back as u64),
        before_to: to - Days::new(back as u64),
        as_of: Utc::now(),
        clubs: ids.len() as i64,
        clubs_compared: had.values().filter(|n| **n > 0).count() as i64,
        total,
        days,
        rows,
    }))
}
