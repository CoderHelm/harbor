//! What a move needs to know from billing, payments and the timetable, in one place.

use std::collections::HashMap;

use chrono::{Datelike, Months, NaiveDate};
use harbor_core::moving::Facts;
use serde::Serialize;
use serde_json::{Map, Value};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::Result;

// -------------------------------------------------------------------- billing

/// What Harbor would bill one payer for a month, and what may explain another amount.
pub struct Expected {
    pub person: Uuid,
    pub name: String,
    pub minor: i64,
    pub facts: Facts,
}

#[derive(FromRow)]
struct Held {
    person: Uuid,
    name: String,
    state: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    cadence: String,
    plan: String,
    minor: i64,
    owed: i64,
    frozen_from: Option<NaiveDate>,
    frozen_to: Option<NaiveDate>,
}

/// The month as Harbor sees it, worked out from memberships and their prices. Bills nobody.
pub async fn month(db: &mut PgConnection, club: Uuid, month: NaiveDate) -> Result<HashMap<Uuid, Expected>> {
    let end = month + Months::new(1);
    let held: Vec<Held> = sqlx::query_as(
        "SELECT a.person_id AS person, p.first_name || ' ' || p.last_name AS name, m.state, m.starts_on, m.ends_on, c.billing_cadence AS cadence, c.name AS plan,
           coalesce((SELECT sum(l.amount_minor) FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.starts_on < $3 AND (l.ends_on IS NULL OR l.ends_on >= $2)), 0)::bigint AS minor,
           coalesce((SELECT sum(e.amount_minor) FROM billing.ledger_entry e WHERE e.account_id = a.id AND e.ledger_code = 'receivable'), 0)::bigint AS owed,
           f.starts_on AS frozen_from, f.ends_on AS frozen_to
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id JOIN catalog.plan c ON c.id = m.plan_id
         LEFT JOIN LATERAL (SELECT starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = m.id AND starts_on < $3 AND (ends_on IS NULL OR ends_on >= $2) ORDER BY starts_on LIMIT 1) f ON true
         WHERE m.club_id = $1",
    )
    .bind(club)
    .bind(month)
    .bind(end)
    .fetch_all(db)
    .await?;
    let mut out: HashMap<Uuid, Expected> = HashMap::new();
    let mut plans: HashMap<Uuid, Vec<String>> = HashMap::new();
    for h in held {
        let e = out.entry(h.person).or_insert_with(|| Expected {
            person: h.person,
            name: h.name.clone(),
            minor: 0,
            facts: Facts { owed_minor: h.owed, ..Facts::default() },
        });
        let f = &mut e.facts;
        let over = h.starts_on >= end || h.ends_on.is_some_and(|d| d < month) || h.cadence == "once";
        if over {
            f.ended |= h.ends_on.is_some_and(|d| d < month);
            continue;
        }
        let whole_freeze = h.state == "frozen" && h.frozen_from.is_none()
            || h.frozen_from.is_some_and(|d| d <= month) && h.frozen_to.is_none_or(|d| d + chrono::Days::new(1) >= end);
        if whole_freeze {
            f.frozen = true;
            continue;
        }
        plans.entry(h.person).or_default().push(h.plan);
        if h.cadence == "yearly" {
            f.yearly = true;
            if h.starts_on.month() != month.month() {
                continue;
            }
        }
        let inside = |d: NaiveDate| (d > month && d < end).then_some(d);
        f.part_of_month =
            f.part_of_month.or(inside(h.starts_on)).or(h.ends_on.and_then(inside)).or(h.frozen_from.and_then(inside)).or(h.frozen_to.and_then(inside));
        e.minor += h.minor;
    }
    for (person, mut plans) in plans {
        plans.dedup();
        if let ([one], Some(e)) = (plans.as_slice(), out.get_mut(&person)) {
            e.facts.plan = Some(one.clone());
        }
    }
    Ok(out)
}

/// Whether Harbor has billed a month for this club, once there is billing to ask.
pub async fn first_bills(db: &mut PgConnection, club: Uuid, since: chrono::DateTime<chrono::Utc>) -> Result<Option<i64>> {
    if !exists(db, "billing.invoice").await? {
        return Ok(None);
    }
    Ok(Some(sqlx::query_scalar("SELECT count(*) FROM billing.invoice WHERE club_id = $1 AND created_at >= $2").bind(club).bind(since).fetch_one(db).await?))
}

async fn exists(db: &mut PgConnection, table: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL").bind(table).fetch_one(db).await?)
}

// ------------------------------------------------------------------- payments

/// Whether Harbor can collect from one payer after the switch.
#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct PayerReady {
    pub person_id: Uuid,
    pub name: String,
    /// `matched`: the payment provider knows this payment method. `unproven`: Harbor holds a reference
    /// nobody has checked with the provider. `missing`: there is none.
    pub state: String,
    pub label: Option<String>,
    /// Why this payer needs none, and who said so.
    pub reason: Option<String>,
    pub reason_by: Option<String>,
}

/// Every active payer of a club. Nothing here asks the payment provider, so nobody is `matched` yet.
pub async fn payers(db: &mut PgConnection, club: Uuid, move_id: Uuid) -> Result<Vec<PayerReady>> {
    Ok(sqlx::query_as(
        "SELECT p.id AS person_id, p.first_name || ' ' || p.last_name AS name, CASE WHEN t.id IS NULL THEN 'missing' ELSE 'unproven' END AS state, t.label,
           r.reason, r.actor ->> 'name' AS reason_by
         FROM billing.account a JOIN people.person p ON p.id = a.person_id
         LEFT JOIN LATERAL (SELECT id, label FROM billing.payment_method WHERE account_id = a.id ORDER BY is_default DESC, id LIMIT 1) t ON true
         LEFT JOIN platform.move_reason r ON r.move_id = $2 AND r.about = 'payer' AND r.key = p.id::text AND r.ended_at IS NULL
         WHERE a.club_id = $1 AND EXISTS (SELECT 1 FROM memberships.membership m JOIN catalog.plan c ON c.id = m.plan_id WHERE m.account_id = a.id AND m.state <> 'ended'
           AND c.billing_cadence <> 'once' AND (SELECT sum(l.amount_minor) FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.ends_on IS NULL) > 0)
         ORDER BY t.id IS NOT NULL, lower(p.last_name), lower(p.first_name), p.id",
    )
    .bind(club)
    .bind(move_id)
    .fetch_all(db)
    .await?)
}

// ------------------------------------------------------------------ timetable

/// One type of class at a club, and what comes along when Harbor takes it over.
#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct ClassKind {
    pub activity_id: Uuid,
    pub name: String,
    /// `there`, `here`, or empty for a club that never followed another system.
    pub runner: Option<String>,
    pub since: Option<chrono::DateTime<chrono::Utc>>,
    /// Weekly times.
    pub series: i64,
    pub sessions: i64,
    /// Sessions ahead with nobody to teach them.
    pub without_coach: i64,
    /// Sessions ahead with no room.
    pub without_room: i64,
    pub booked: i64,
    pub waiting: i64,
    /// Changes that came from the current system since, and were not applied.
    pub incoming: i64,
}

/// Every type of class with something ahead. Nothing when this install has no timetable.
pub async fn classes(db: &mut PgConnection, club: Uuid) -> Result<Option<Vec<ClassKind>>> {
    if !exists(db, "bookings.session").await? {
        return Ok(None);
    }
    let coaches = if exists(db, "bookings.session_staff").await? {
        "count(DISTINCT s.id) FILTER (WHERE NOT EXISTS (SELECT 1 FROM bookings.session_staff i WHERE i.session_id = s.id))"
    } else {
        "0::bigint"
    };
    let sql = format!(
        "SELECT a.id AS activity_id, a.name, platform.runner($1, 'classes', NULL, a.id) AS runner,
           (SELECT since FROM platform.run_by r WHERE r.club_id = $1 AND r.area = 'classes' AND (r.activity_id = a.id OR r.activity_id IS NULL) ORDER BY r.activity_id NULLS LAST LIMIT 1) AS since,
           (SELECT count(*) FROM bookings.pattern p WHERE p.club_id = $1 AND p.activity_id = a.id) AS series, count(DISTINCT s.id) AS sessions, {coaches} AS without_coach,
           count(DISTINCT s.id) FILTER (WHERE s.space_id IS NULL) AS without_room, count(b.id) FILTER (WHERE b.state = 'booked') AS booked, count(b.id) FILTER (WHERE b.state = 'waiting') AS waiting,
           (SELECT count(*) FROM platform.incoming_change c WHERE c.club_id = $1 AND c.settled_at IS NULL AND c.values ->> 'activity_id' = a.id::text) AS incoming
         FROM bookings.activity a JOIN bookings.session s ON s.activity_id = a.id AND s.club_id = $1 AND s.starts_at > now() AND s.state <> 'cancelled'
         LEFT JOIN bookings.booking b ON b.session_id = s.id GROUP BY a.id, a.name ORDER BY a.name"
    );
    Ok(Some(sqlx::query_as(crate::db::fixed(sql)).bind(club).fetch_all(db).await?))
}

/// The series, sessions ahead and bookings of some types of class, as rows by id.
pub async fn class_rows(db: &mut PgConnection, club: Uuid, activities: &[Uuid]) -> Result<Vec<(&'static str, Uuid, Map<String, Value>)>> {
    let mut out = Vec::new();
    if !exists(db, "bookings.session").await? {
        return Ok(out);
    }
    for (file, sql) in [
        ("class_series", "SELECT p.id, to_jsonb(p) - 'version' - 'updated_at' FROM bookings.pattern p WHERE p.club_id = $1 AND p.activity_id = ANY($2)"),
        (
            "class_sessions",
            "SELECT s.id, to_jsonb(s) - 'version' - 'updated_at' - 'taken' - 'waiting' FROM bookings.session s WHERE s.club_id = $1 AND s.activity_id = ANY($2) AND s.starts_at > now() - interval '60 days'",
        ),
        (
            "class_bookings",
            "SELECT b.id, to_jsonb(b) - 'version' - 'updated_at' FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
             WHERE s.club_id = $1 AND s.activity_id = ANY($2) AND s.starts_at > now() - interval '60 days'",
        ),
    ] {
        let rows: Vec<(Uuid, Value)> = sqlx::query_as(sql).bind(club).bind(activities).fetch_all(&mut *db).await?;
        out.extend(rows.into_iter().filter_map(|(id, v)| if let Value::Object(m) = v { Some((file, id, m)) } else { None }));
    }
    Ok(out)
}
