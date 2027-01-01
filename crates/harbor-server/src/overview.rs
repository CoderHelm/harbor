use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::error::{Error, Problem, Result};
use crate::lists;
use crate::moves::again::{self, StandsStill};
use crate::moving_payments::nobody::{self, NobodyCharges, billed_by, billed_monthly};
use crate::people_find::{self, Attention, looked_after};

#[derive(Serialize, FromRow, ToSchema)]
pub struct Totals {
    pub people: i64,
    pub households: i64,
    pub active: i64,
    pub frozen: i64,
    pub pending: i64,
    /// Active memberships with a last day in the next 30 days.
    pub ending_soon: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ClubStanding {
    pub id: Uuid,
    pub name: String,
    pub active: i64,
    pub frozen: i64,
    /// What active memberships are billed each month in the currency of the club. A yearly price counts for a twelfth. Only of the members Harbor bills, and null where it bills none, or for whoever does not see the billing of the club.
    pub monthly_minor: Option<i64>,
    pub currency: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Month {
    pub month: NaiveDate,
    pub started: i64,
    pub ended: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Overview {
    pub totals: Totals,
    pub clubs: Vec<ClubStanding>,
    pub months: Vec<Month>,
    /// Only what needs someone. Empty when all is well.
    pub attention: Vec<Attention>,
    /// Clubs whose members nobody charges, as far as Harbor knows. Empty when all is well, and for whoever does not see their billing.
    pub nobody_charges: Vec<NobodyCharges>,
    /// Switches to Harbor, or back, that do not come to their end by themselves. Empty when all is well.
    pub stands_still: Vec<StandsStill>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Stand {
    /// Counts what needs someone at this club only. The rest stays about every club.
    pub club_id: Option<Uuid>,
    /// Everything only about these clubs: `region:<id>`, `club:<id>` or `set:<id>`.
    pub scope: Option<String>,
}

type Clubs = Option<Vec<Uuid>>;

async fn totals(pool: &PgPool, mine: &Clubs) -> Result<Totals> {
    let mut q = QueryBuilder::new("SELECT (SELECT count(*) FROM people.person p");
    if let Some(mine) = mine {
        looked_after(q.push(" JOIN people.listed r ON r.id = p.id AND "), mine);
    }
    q.push(" WHERE p.status = 'active') AS people, ");
    match mine {
        None => drop(q.push("(SELECT count(*) FROM people.household)")),
        Some(mine) => {
            looked_after(q.push("(SELECT count(DISTINCT h.household_id) FROM people.household_member h JOIN people.listed r ON r.id = h.person_id AND "), mine);
            q.push(")");
        }
    }
    q.push(
        " AS households, count(*) FILTER (WHERE state = 'active') AS active, count(*) FILTER (WHERE state = 'frozen') AS frozen,
           count(*) FILTER (WHERE state = 'pending') AS pending,
           (SELECT count(*) FROM (SELECT id, platform.local(now(), zone_moments, zone_offsets)::date AS today FROM platform.club) c
             JOIN memberships.membership m ON m.club_id = c.id AND m.state = 'active' AND m.ends_on BETWEEN c.today AND c.today + 30 WHERE ",
    );
    q.push_bind(mine).push("::uuid[] IS NULL OR c.id = ANY(").push_bind(mine).push(")) AS ending_soon FROM memberships.membership WHERE ");
    q.push_bind(mine).push("::uuid[] IS NULL OR club_id = ANY(").push_bind(mine).push(")");
    Ok(q.build_query_as().persistent(false).fetch_one(pool).await?)
}

/// What they are billed is counted for each plan already.
async fn standings(pool: &PgPool, mine: &Clubs, bills: &Clubs) -> Result<Vec<ClubStanding>> {
    Ok(sqlx::query_as(
        concat!("SELECT c.id, c.name, coalesce(m.active, 0) AS active, coalesce(m.frozen, 0) AS frozen,
           CASE WHEN h.billed_by IN ('harbor', 'some_members') AND ($2::uuid[] IS NULL OR c.id = ANY($2)) THEN coalesce(b.month_minor, 0) END AS monthly_minor, c.currency::text AS currency
         FROM platform.club c JOIN ", billed_by!(), " h ON h.club_id = c.id
         LEFT JOIN (SELECT club_id, count(*) FILTER (WHERE state = 'active') AS active, count(*) FILTER (WHERE state = 'frozen') AS frozen FROM memberships.membership GROUP BY club_id) m ON m.club_id = c.id
         LEFT JOIN ", billed_monthly!("platform.today(NULL)"), " b ON b.club_id = c.id AND b.currency = c.currency
         WHERE c.state <> 'closed' AND ($1::uuid[] IS NULL OR c.id = ANY($1)) ORDER BY active DESC, c.name"),
    )
    .bind(mine)
    .bind(bills)
    .fetch_all(pool)
    .await?)
}

/// Up to the month it is where the day begins first. Each club counts to its own day.
async fn months(pool: &PgPool, mine: &Clubs) -> Result<Vec<Month>> {
    Ok(sqlx::query_as(
        "WITH c AS MATERIALIZED (SELECT id, platform.local(now(), zone_moments, zone_offsets)::date AS today FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1)),
           m AS (SELECT (date_trunc('month', coalesce((SELECT max(today) FROM c), platform.today(NULL))) - n * interval '1 month')::date AS month FROM generate_series(0, 11) n),
           s AS (SELECT date_trunc('month', starts_on)::date AS month, count(*) AS n FROM memberships.membership JOIN c ON c.id = club_id
             WHERE starts_on >= (SELECT min(month) FROM m) AND starts_on <= c.today GROUP BY 1),
           e AS (SELECT date_trunc('month', ends_on)::date AS month, count(*) AS n FROM memberships.membership
             WHERE state = 'ended' AND ends_on >= (SELECT min(month) FROM m) AND ($1::uuid[] IS NULL OR club_id = ANY($1)) GROUP BY 1)
         SELECT m.month, coalesce(s.n, 0) AS started, coalesce(e.n, 0) AS ended FROM m LEFT JOIN s ON s.month = m.month LEFT JOIN e ON e.month = m.month ORDER BY m.month",
    )
    .bind(mine)
    .fetch_all(pool)
    .await?)
}

/// How the clubs stand today.
#[utoipa::path(get, path = "/v1/overview", operation_id = "readOverview", tag = "Overview", params(Stand),
    responses((status = 200, body = Overview), (status = 422, body = Problem)))]
pub async fn overview(State(app): State<App>, caller: Caller, Query(q): Query<Stand>) -> Result<Json<Overview>> {
    let mine = caller.clubs("people.read")?;
    let at = lists::scope(&mut *app.pool.acquire().await?, q.scope.as_deref(), mine.as_deref()).await?;
    let needs = q.scope.zip(at.clone()).or(q.club_id.map(|c| (format!("club:{c}"), vec![c])));
    let mine = overlap(mine, at);
    let bills = overlap(mine.clone(), caller.clubs_or_none("billing.read"));
    let (totals, clubs, months, attention, nobody_charges, stands_still) = tokio::try_join!(
        totals(&app.pool, &mine),
        standings(&app.pool, &mine, &bills),
        months(&app.pool, &mine),
        async { people_find::attention(&mut *app.pool.acquire().await?, &caller, needs).await },
        async { nobody::found(&mut *app.pool.acquire().await?, bills.as_deref()).await },
        async { again::standing(&mut *app.pool.acquire().await?, mine.as_deref()).await },
    )?;
    Ok(Json(Overview { totals, clubs, months, attention, nobody_charges, stands_still }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct AuditEntry {
    pub id: Uuid,
    pub occurred_at: DateTime<Utc>,
    #[schema(value_type = Object)]
    pub actor: Value,
    pub action: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    /// The name of the member of staff, role, key or provider it is about.
    pub subject_name: Option<String>,
    pub person_id: Option<Uuid>,
    pub person_name: Option<String>,
    #[schema(value_type = Option<Object>)]
    pub before: Option<Value>,
    #[schema(value_type = Option<Object>)]
    pub after: Option<Value>,
}

#[derive(Serialize, ToSchema)]
pub struct AuditPage {
    pub entries: Vec<AuditEntry>,
    pub next: Option<Uuid>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditFind {
    pub person_id: Option<Uuid>,
    /// The id of the last entry you have.
    pub after: Option<Uuid>,
    /// `false` leaves out who signed in and out.
    pub sign_ins: Option<bool>,
    pub limit: Option<i64>,
}

/// Who did what, newest first.
#[utoipa::path(get, path = "/v1/audit-log", operation_id = "readAuditLog", tag = "Audit", params(AuditFind), responses((status = 200, body = AuditPage)))]
pub async fn audit_log(State(app): State<App>, caller: Caller, Query(q): Query<AuditFind>) -> Result<Json<AuditPage>> {
    // Someone at some clubs sees what was done to people there, and the cash drawers there if the billing is theirs to see. The rest reaches every club.
    let mine = caller.clubs("audit.read")?;
    let bills = overlap(mine.clone(), caller.clubs_or_none("billing.read"));
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    // The emergency administrator sees no members and no money, so nothing that was done to them either.
    let only = caller.in_an_emergency().then_some(crate::sign_in_rule::EMERGENCY_SUBJECTS);
    if let Some(after) = q.after {
        let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM platform.audit_log WHERE id = $1").bind(after).fetch_optional(&app.pool).await?;
        known.ok_or_else(|| Error::invalid("after", "Start from the first page again."))?;
    }
    let mut entries: Vec<AuditEntry> = sqlx::query_as(
        "SELECT a.id, a.occurred_at, a.actor, a.action, a.subject_type, a.subject_id,
           COALESCE(CASE a.subject_type
             WHEN 'staff_user' THEN (SELECT name FROM platform.staff_user WHERE id = a.subject_id)
             WHEN 'role' THEN (SELECT name FROM platform.role WHERE id = a.subject_id)
             WHEN 'sign_in_provider' THEN (SELECT name FROM platform.sign_in_provider WHERE id = a.subject_id)
             WHEN 'region' THEN (SELECT name FROM platform.region WHERE id = a.subject_id)
             WHEN 'club_set' THEN (SELECT name FROM platform.club_set WHERE id = a.subject_id)
             WHEN 'api_key' THEN (SELECT name FROM platform.api_key WHERE id = a.subject_id) END, a.after->>'name', a.before->>'name') AS subject_name, a.person_id,
           (SELECT first_name || ' ' || last_name FROM people.person WHERE id = a.person_id) AS person_name, a.before, a.after
         FROM platform.audit_log a
         WHERE ($1::uuid IS NULL OR a.person_id = $1) AND ($4::uuid[] IS NULL OR people.at_clubs(a.person_id, $4)
             OR (a.subject_type = 'drawer' AND EXISTS (SELECT 1 FROM desk.drawer d WHERE d.id = a.subject_id AND ($6::uuid[] IS NULL OR d.club_id = ANY($6)))))
           AND ($7::text[] IS NULL OR (a.subject_type = ANY($7) AND a.person_id IS NULL))
           AND ($2::uuid IS NULL OR (a.occurred_at, a.id) < (SELECT occurred_at, id FROM platform.audit_log WHERE id = $2))
           AND ($5 OR a.action <> ALL(ARRAY['session.started', 'session.ended', 'session.proved_again', 'member.signed_in', 'member.signed_out']))
         ORDER BY a.occurred_at DESC, a.id DESC LIMIT $3",
    )
    .bind(q.person_id)
    .bind(q.after)
    .bind(limit + 1)
    .bind(mine)
    .bind(q.sign_ins.unwrap_or(true))
    .bind(bills)
    .bind(only)
    .fetch_all(&app.pool)
    .await?;
    let more = entries.len() as i64 > limit;
    entries.truncate(limit as usize);
    let next = entries.last().filter(|_| more).map(|e| e.id);
    Ok(Json(AuditPage { entries, next }))
}
