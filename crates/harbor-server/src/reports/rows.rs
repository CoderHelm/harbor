use axum::Json;
use axum::extract::{Query, State};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::attendance::{LED, key, reach};
use super::numbers::{ATTENDANCE, CANCELLED, find};
use super::{hours, may, moment, reaches, scope};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Result};

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportRowsAsked {
    /// The code of the number, such as `joined`, `left` for the memberships whose last day it was, or `taught` for the classes of one coach.
    pub number: String,
    pub day: NaiveDate,
    /// The first day, when it is about several. Then `day` is the last one.
    pub from: Option<NaiveDate>,
    /// Only what one row of a report counts, with the id of that row in `key`. For classes `class`, `coach`, `room`, `hour`, `weekday` or `club`, and for people `plan` or `club`.
    pub by: Option<String>,
    pub key: Option<String>,
    /// `club:<id>` for one club, `region:<id>` or `set:<id>` for those in it. Left out is every club you may see.
    pub scope: Option<String>,
    /// What `next` said on the page before.
    pub after: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportRows {
    pub rows: Vec<ReportRow>,
    pub next: Option<String>,
    /// How many rows there are, on the first page only.
    pub total: Option<ReportRowsTotal>,
}

#[derive(Serialize, ToSchema)]
pub struct ReportRowsTotal {
    pub count: i64,
    /// Always true here: these are the very rows the number counts.
    pub exact: bool,
    /// The number itself.
    pub value: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ReportRow {
    /// The membership or the session.
    pub id: Uuid,
    /// The member, or the class.
    pub name: String,
    pub club_id: Uuid,
    pub club_name: String,
    /// What it adds to the number.
    pub value: i64,
    pub person_id: Option<Uuid>,
    /// The plan of a membership.
    pub plan: Option<String>,
    /// The last day of a membership that ends.
    pub last_day: Option<NaiveDate>,
    /// It was cancelled, and that was taken back later.
    pub taken_back: Option<bool>,
    /// The first day of a membership.
    pub starts_on: Option<NaiveDate>,
    /// What the membership costs, without what holds only for a while.
    pub price_minor: Option<i64>,
    pub currency: Option<String>,
    /// How often that is billed, such as `monthly`.
    pub every: Option<String>,
    /// Who sold it, or the name of the key that did.
    pub sold_by: Option<String>,
    /// `staff` sold it, a website or another system did with an API `key`, or it is from an `import`.
    pub came_by: Option<String>,
    /// When a class began, as the club's clock shows it.
    pub starts_local: Option<String>,
    pub places: Option<i64>,
    pub booked: Option<i64>,
    pub no_shows: Option<i64>,
    pub late_cancellations: Option<i64>,
    /// People booked, and nobody said who came.
    pub not_marked: Option<bool>,
    /// What the coach did in a class they taught: `lead`, `assistant` or `cover`.
    pub role: Option<String>,
    /// What it is ordered by.
    #[serde(skip)]
    #[schema(ignore)]
    place: String,
}

type Cursor = (String, Uuid);

/// The plan a membership was on when it was counted: before its first change of plan after that day.
const PLAN: &str = "coalesce((SELECT (c.details ->> 'from_plan')::uuid FROM memberships.membership_change c WHERE c.membership_id = x.about
  AND c.kind = 'change_plan' AND c.state = 'done' AND c.effective_on > x.day ORDER BY c.number LIMIT 1), (SELECT plan_id FROM memberships.membership WHERE id = x.about))";

/// The rows one number counts on a day or over several: classes by the time they begin, people by the day and then by name. For what is about a person it also takes the permission to see people there.
#[utoipa::path(get, path = "/v1/reports/rows/page", operation_id = "listReportRows", tag = "Reports", params(ReportRowsAsked),
    responses((status = 200, body = ReportRows), (status = 422, body = crate::error::Problem)))]
pub async fn report_rows(State(app): State<App>, caller: Caller, Query(q): Query<ReportRowsAsked>) -> Result<Json<ReportRows>> {
    let number = find(&q.number).ok_or_else(|| Error::invalid("number", "There is no such number."))?;
    let taught = number.code == "taught";
    let classes = taught || number.code == ATTENDANCE;
    if taught && (q.by.as_deref() != Some("coach") || q.key.is_none()) {
        return Err(Error::invalid("by", "Choose coach, and a key."));
    }
    let only_key = match (q.by.as_deref(), &q.key) {
        (None, None) => None,
        (Some(by), Some(_)) if classes => Some((by, key(by).ok_or_else(|| Error::invalid("by", "Choose class, coach, room, hour, weekday or club."))?)),
        (Some("plan"), Some(_)) => Some(("plan", PLAN)),
        (Some("club"), Some(_)) => Some(("club", "x.club_id")),
        _ => return Err(Error::invalid("by", "Choose plan or club, and a key.")),
    };
    let from = q.from.unwrap_or(q.day);
    if !(0..364).contains(&(q.day - from).num_days()) {
        return Err(Error::invalid("from", "Choose a span of 1 day to 52 weeks."));
    }
    let days: Vec<NaiveDate> = from.iter_days().take_while(|d| *d <= q.day).collect();
    let mine = if taught { hours(&caller)? } else { may(&caller, number.needs)? };
    let split = if !taught && let Some(("coach", _)) = only_key { reach(&caller, "coach")?.1 } else { None };
    let people = if classes { None } else { caller.clubs("people.read")? };
    let after: Option<Cursor> = match q.after.as_deref() {
        None => None,
        Some(text) => Some(
            BASE64_URL_SAFE_NO_PAD
                .decode(text)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .ok_or_else(|| Error::invalid("after", "Start from the first page again."))?,
        ),
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut tx = moment(&app).await?;
    let sees = |club: Uuid| reaches(&mine, club) && reaches(&people, club) && reaches(&split, club);
    let only = scope(&mut tx, q.scope.as_deref(), sees).await?;
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)").bind(only).fetch_all(&mut *tx).await?;
    let clubs: Vec<Uuid> = clubs.into_iter().filter(|c| sees(*c)).collect();

    let coach = "FROM bookings.session_staff st JOIN bookings.session t ON t.id = st.session_id
        WHERE st.session_id = x.about AND st.removed_at IS NULL AND st.instructor_id::text = $3 AND NOT bookings.is_away(st.instructor_id, t.starts_at, t.ends_at)";
    // The key is $3 in both questions, and always asked for, so that it is never left without a use.
    let those = match only_key {
        Some(_) if taught => format!("WHERE EXISTS (SELECT 1 {coach})"),
        Some((_, key)) if !classes => format!("WHERE {key}::text = $3"),
        Some((_, key)) => format!(
            "WHERE EXISTS (SELECT 1 FROM bookings.session s JOIN platform.club c ON c.id = s.club_id {} WHERE s.id = x.about AND coalesce({key}, 'none') = $3)",
            if key.starts_with("st.") { LED } else { "" }
        ),
        None => "WHERE $3::text IS NULL".into(),
    };
    let total = match after {
        Some(_) => None,
        None => {
            let sql = format!("SELECT count(*), coalesce(sum(value), 0)::bigint FROM ({}) x {those}", number.counted);
            let (count, value) = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&clubs).bind(&days).bind(&q.key).fetch_one(&mut *tx).await?;
            Some(ReportRowsTotal { count, exact: true, value })
        }
    };
    let shown = if classes {
        let role = if taught { format!("(SELECT st.role {coach})") } else { "NULL::text".into() };
        format!(
        "SELECT x.about AS id, coalesce(s.title, a.name) AS name, x.club_id, c.name AS club_name, x.value, NULL::uuid AS person_id, NULL::text AS plan, NULL::date AS last_day,
           NULL::boolean AS taken_back, to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS starts_local, x.parts[2] AS places, x.parts[3] AS booked,
           x.parts[4] AS no_shows, x.parts[5] AS late_cancellations, x.parts[6] = 1 AS not_marked,
           NULL::date AS starts_on, NULL::bigint AS price_minor, NULL::text AS currency, NULL::text AS every, NULL::text AS sold_by, NULL::text AS came_by, {role} AS role,
           to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD HH24:MI ') || lower(coalesce(s.title, a.name)) AS place
         FROM counted x JOIN platform.club c ON c.id = x.club_id JOIN bookings.session s ON s.id = x.about JOIN bookings.activity a ON a.id = s.activity_id"
        )
    } else {
        format!("SELECT x.about AS id, coalesce(p.first_name || ' ' || p.last_name, '') AS name, x.club_id, c.name AS club_name, x.value, p.id AS person_id, l.name AS plan,
           m.ends_on AS last_day, x.parts[1] = 1 AS taken_back, NULL::text AS starts_local, NULL::bigint AS places, NULL::bigint AS booked, NULL::bigint AS no_shows,
           NULL::bigint AS late_cancellations, NULL::boolean AS not_marked,
           m.starts_on, price.amount_minor AS price_minor, price.currency::text AS currency, l.billing_cadence AS every,
           CASE WHEN b.how = 'joined' THEN b.made_by ->> 'name' END AS sold_by, CASE WHEN b.how = 'brought_in' THEN 'import' ELSE b.made_by ->> 'kind' END AS came_by, NULL::text AS role, x.day || ' ' || lower(coalesce(p.first_name || ' ' || p.last_name, '')) AS place
         FROM counted x JOIN platform.club c ON c.id = x.club_id JOIN memberships.membership m ON m.id = x.about JOIN catalog.plan l ON l.id = {PLAN}
         LEFT JOIN memberships.membership_start b ON b.membership_id = m.id
         LEFT JOIN LATERAL (SELECT amount_minor, currency FROM memberships.membership_price_line WHERE membership_id = m.id AND NOT for_a_while
           ORDER BY (reason = 'imported' AND b.membership_id IS NULL) DESC, (starts_on <= x.day) DESC, starts_on DESC LIMIT 1) price ON true
         LEFT JOIN LATERAL (SELECT person_id FROM memberships.membership_person WHERE membership_id = m.id ORDER BY (role = 'holder') DESC, starts_on DESC, id LIMIT 1) h ON true
         LEFT JOIN people.person p ON p.id = h.person_id")
    };
    let sql = format!(
        "WITH counted AS (SELECT * FROM ({}) x {those}), shown AS ({shown}) SELECT * FROM shown WHERE $4::text IS NULL OR (place, id) > ($4, $5) ORDER BY place, id LIMIT $6",
        number.counted
    );
    let (place, id) = after.unzip();
    let mut rows: Vec<ReportRow> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&clubs).bind(&days).bind(&q.key).bind(place).bind(id).bind(limit + 1).fetch_all(&mut *tx).await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = match rows.last().filter(|_| more) {
        Some(last) => Some(BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&(&last.place, last.id))?)),
        None => None,
    };
    if number.code != CANCELLED {
        rows.iter_mut().for_each(|r| r.taken_back = None);
    }
    tx.commit().await?;
    Ok(Json(ReportRows { rows, next, total }))
}
