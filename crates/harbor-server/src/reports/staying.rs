use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{may, moment, reaches, scope};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};

/// After how many months it is asked who is still there.
const AFTER: [u32; 5] = [1, 3, 6, 12, 24];
/// The months of joining it shows, with the one that goes on. The oldest is the first whose members can have been there for the longest time.
const MONTHS: u32 = 26;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportStayingAsked {
    /// `club:<id>` for one club, `region:<id>` or `set:<id>` for those in it. Left out is every club you may see.
    pub scope: Option<String>,
}

/// Of the memberships that began in a month, those that still went on some months after their first day. Never an average of those who left,
/// as that knows only the ones who left early.
#[derive(Serialize, ToSchema)]
pub struct ReportStaying {
    pub as_of: DateTime<Utc>,
    /// How many clubs it counts.
    pub clubs: i64,
    /// The months after the first day that `stayed` of each row is about, in its order.
    pub after: Vec<i64>,
    /// The latest month first.
    pub rows: Vec<ReportStayingRow>,
    /// Memberships that began in these months and were brought in from another system. They are not counted: those that ended before the move are not known, so more would seem to stay.
    pub brought_in: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ReportStayingRow {
    /// The first day of the month.
    pub month: NaiveDate,
    /// Memberships that began in it, at the club where they began.
    pub joined: i64,
    /// Those of them that still went on so many months after their first day. Null while that day is not over for all of them.
    pub stayed: Vec<Option<i64>>,
}

/// $1 are the clubs, $2 the first and $3 the last day of joining.
fn stayed() -> String {
    let after: Vec<String> =
        AFTER.iter().map(|n| format!("count(*) FILTER (WHERE known AND (ends_on IS NULL OR ends_on >= (starts_on + interval '{n} months')::date))")).collect();
    format!(
        "WITH moved AS MATERIALIZED (SELECT DISTINCT ON (c.membership_id) c.membership_id, (c.details ->> 'from_club')::uuid AS club_id
             FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id
             WHERE c.kind = 'transfer_club' AND c.state = 'done' AND c.effective_on > m.starts_on ORDER BY c.membership_id, c.number),
           x AS (SELECT m.starts_on, m.ends_on, coalesce(b.how = 'joined', false) AS known FROM memberships.membership m
             LEFT JOIN memberships.membership_start b ON b.membership_id = m.id LEFT JOIN moved mv ON mv.membership_id = m.id
             WHERE m.void_from IS NULL AND m.starts_on BETWEEN $2 AND $3 AND coalesce(mv.club_id, m.club_id) = ANY($1))
         SELECT date_trunc('month', starts_on)::date, count(*) FILTER (WHERE known), count(*) FILTER (WHERE NOT known), ARRAY[{}] FROM x GROUP BY 1",
        after.join(", ")
    )
}

/// How long members stay: of those who joined in each month, how many were still there after 1, 3, 6, 12 and 24 months.
#[utoipa::path(get, path = "/v1/reports/staying", operation_id = "readReportStaying", tag = "Reports", params(ReportStayingAsked),
    responses((status = 200, body = ReportStaying), (status = 422, body = crate::error::Problem)))]
pub async fn report_staying(State(app): State<App>, caller: Caller, Query(q): Query<ReportStayingAsked>) -> Result<Json<ReportStaying>> {
    let reach = may(&caller, "memberships.read")?;
    let mut tx = moment(&app).await?;
    let only = scope(&mut tx, q.scope.as_deref(), |club| reaches(&reach, club)).await?;
    let clubs: Vec<(Uuid, NaiveDate)> =
        sqlx::query_as("SELECT id, platform.local(now(), zone_moments, zone_offsets)::date FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)")
            .bind(only)
            .fetch_all(&mut *tx)
            .await?;
    let clubs: Vec<_> = clubs.into_iter().filter(|(id, _)| reaches(&reach, *id)).collect();
    // The last day that is over at all of them.
    let over = clubs.iter().map(|c| c.1).min().unwrap_or_else(|| Utc::now().date_naive()) - Days::new(1);
    let late = || Error::invalid("scope", "The date of this club is not right.");
    let newest = over.with_day(1).ok_or_else(late)?;
    let oldest = newest.checked_sub_months(Months::new(MONTHS - 1)).ok_or_else(late)?;
    let ids: Vec<Uuid> = clubs.iter().map(|c| c.0).collect();
    let found: Vec<(NaiveDate, i64, i64, Vec<i64>)> =
        sqlx::query_as(sqlx::AssertSqlSafe(stayed())).bind(&ids).bind(oldest).bind(over).fetch_all(&mut *tx).await?;
    tx.commit().await?;

    let rows = (0..MONTHS)
        .filter_map(|n| {
            let month = newest.checked_sub_months(Months::new(n))?;
            let last = month.checked_add_months(Months::new(1))? - Days::new(1);
            let its = found.iter().find(|f| f.0 == month);
            let stayed = AFTER.iter().enumerate().map(|(i, n)| {
                let there = last.checked_add_months(Months::new(*n)).is_some_and(|day| day <= over);
                there.then(|| its.and_then(|f| f.3.get(i)).copied().unwrap_or(0))
            });
            Some(ReportStayingRow { month, joined: its.map_or(0, |f| f.1), stayed: stayed.collect() })
        })
        .collect();
    Ok(Json(ReportStaying {
        as_of: Utc::now(),
        clubs: ids.len() as i64,
        after: AFTER.map(i64::from).into(),
        rows,
        brought_in: found.iter().map(|f| f.2).sum(),
    }))
}
