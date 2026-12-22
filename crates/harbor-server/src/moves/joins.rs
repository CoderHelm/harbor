//! What a move needs to know from billing, payments and the timetable, in one place.

use std::collections::HashMap;

use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use harbor_core::moving::Facts;
use serde::Serialize;
use serde_json::{Map, Value};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::turn::Turn;
use crate::billing::owed::{self, Owed, Since};
use crate::billing::settings;
use crate::error::Result;

/// What Harbor would bill one payer for a month, and what may explain another amount.
pub struct Expected {
    pub person: Uuid,
    pub name: String,
    pub minor: i64,
    pub facts: Facts,
}

#[derive(FromRow)]
struct Held {
    membership: Uuid,
    person: Uuid,
    name: String,
    state: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    cadence: String,
    plan: String,
    owed: i64,
    frozen_from: Option<NaiveDate>,
    frozen_to: Option<NaiveDate>,
}

/// The month as Harbor would bill it, by the same rules as a billing run. Bills nobody.
pub async fn month(db: &mut PgConnection, club: Uuid, month: NaiveDate) -> Result<HashMap<Uuid, Expected>> {
    let end = month + Months::new(1);
    let held: Vec<Held> = sqlx::query_as(
        "SELECT m.id AS membership, a.person_id AS person, p.first_name || ' ' || p.last_name AS name, m.state, m.starts_on, m.ends_on, c.billing_cadence AS cadence, c.name AS plan,
           coalesce((SELECT sum(e.amount_minor) FROM billing.ledger_entry e WHERE e.account_id = a.id AND e.ledger_code = 'receivable'), 0)::bigint AS owed,
           f.starts_on AS frozen_from, f.ends_on AS frozen_to
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id JOIN catalog.plan c ON c.id = m.plan_id
         LEFT JOIN LATERAL (SELECT starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = m.id AND starts_on < $3 AND (ends_on IS NULL OR ends_on >= $2) ORDER BY starts_on LIMIT 1) f ON true
         WHERE m.club_id = $1",
    )
    .bind(club)
    .bind(month)
    .bind(end)
    .fetch_all(&mut *db)
    .await?;
    let mut amounts: HashMap<Uuid, i64> = HashMap::new();
    let prorate = settings::club(db, club).await?.settings.prorate;
    for o in owed::owed(db, club, month, prorate, Since::Never, None).await? {
        *amounts.entry(o.membership_id).or_default() += o.amount();
    }
    let mut out: HashMap<Uuid, Expected> = HashMap::new();
    let mut plans: HashMap<Uuid, Vec<String>> = HashMap::new();
    for h in held {
        let e = out.entry(h.person).or_insert_with(|| Expected {
            person: h.person,
            name: h.name.clone(),
            minor: 0,
            facts: Facts { owed_minor: h.owed, ..Facts::default() },
        });
        e.minor += amounts.get(&h.membership).copied().unwrap_or(0);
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
    }
    for (person, mut plans) in plans {
        plans.dedup();
        if let ([one], Some(e)) = (plans.as_slice(), out.get_mut(&person)) {
            e.facts.plan = Some(one.clone());
        }
    }
    Ok(out)
}

/// Members who are frozen now with no last day, or the payer when nobody is on the membership. A frozen member pays nothing for the plan, so nobody bills them until somebody ends the freeze.
pub async fn endless_freezes(db: &mut PgConnection, club: Uuid) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT p.first_name || ' ' || p.last_name FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id JOIN billing.account a ON a.id = m.account_id
         CROSS JOIN LATERAL (SELECT (now() AT TIME ZONE c.time_zone)::date AS today) t
         CROSS JOIN LATERAL (SELECT coalesce(array_agg(w.person_id), ARRAY[a.person_id]) AS ids FROM memberships.membership_person w
           WHERE w.membership_id = m.id AND (w.ends_on IS NULL OR w.ends_on >= t.today)) on_it
         JOIN people.person p ON p.id = ANY(on_it.ids)
         WHERE m.club_id = $1 AND m.state = 'frozen' AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f
           WHERE f.membership_id = m.id AND f.starts_on <= t.today AND f.ends_on >= t.today)
         GROUP BY p.id ORDER BY lower(p.last_name), lower(p.first_name), p.id",
    )
    .bind(club)
    .fetch_all(db)
    .await?)
}

/// How many bills Harbor made for a club since a moment.
pub async fn first_bills(db: &mut PgConnection, club: Uuid, since: DateTime<Utc>) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT count(*) FROM billing.invoice WHERE club_id = $1 AND created_at >= $2").bind(club).bind(since).fetch_one(db).await?)
}

/// What these memberships owe that has fallen due and nobody has billed.
pub async fn owed_now(db: &mut PgConnection, club: Uuid, memberships: &[Uuid]) -> Result<Vec<Owed>> {
    let club = settings::club(db, club).await?;
    let today = club.today;
    let owed = owed::owed(db, club.id, today, club.settings.prorate, Since::AnySystem, Some(memberships)).await?;
    Ok(owed.into_iter().filter(|o| o.from <= today).collect())
}

/// Records what the previous system billed, where Harbor keeps what it billed itself.
pub async fn billed_there(tx: &mut PgConnection, membership_id: Uuid, from: NaiveDate, to: NaiveDate, source: &str, why: &str) -> Result<()> {
    owed::billed_before(tx, owed::Before { membership_id, from, to, billed_by: source, reference: Some(why), amount_minor: None }).await?;
    Ok(())
}

/// Ends what was said about bills that fell due, since after another switch it has to be asked again.
pub async fn forget_due(tx: &mut PgConnection, move_id: Uuid, club: Uuid, turn: Uuid, people: bool) -> Result<()> {
    sqlx::query(
        "UPDATE platform.move_reason r SET ended_at = now() FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
         WHERE r.move_id = $1 AND r.about = 'due' AND r.ended_at IS NULL AND m.id::text = split_part(r.key, ' ', 1) AND m.club_id = $2
           AND CASE WHEN $4 THEN EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = $3 AND h.person_id = a.person_id)
             ELSE NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.club_id = $2 AND h.person_id = a.person_id AND h.ended_at IS NULL) END",
    )
    .bind(move_id)
    .bind(club)
    .bind(turn)
    .bind(people)
    .execute(tx)
    .await?;
    Ok(())
}

/// Days Harbor billed one membership for.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct BilledHere {
    pub old_id: Option<String>,
    pub payer: String,
    pub plan: String,
    #[serde(rename = "from")]
    #[sqlx(rename = "first_day")]
    pub from: NaiveDate,
    #[serde(rename = "to")]
    #[sqlx(rename = "last_day")]
    pub to: NaiveDate,
    pub amount_minor: i64,
    pub currency: String,
    /// `paid`, `open`, or `on its way` for a bank payment that is not settled.
    pub state: String,
}

pub async fn billed_here(db: &mut PgConnection, club: Uuid, source: &str, turn: &Turn) -> Result<Vec<BilledHere>> {
    Ok(sqlx::query_as(
        "SELECT (SELECT source_key FROM platform.import_record r WHERE r.source = $2 AND r.file = 'people' AND r.target_id = p.id LIMIT 1) AS old_id,
           p.first_name || ' ' || p.last_name AS payer, c.name AS plan, d.first_day, d.last_day, coalesce(d.amount_minor, 0)::bigint AS amount_minor, a.currency::text AS currency,
           CASE WHEN bill.id IS NULL OR (SELECT open_minor FROM billing.invoice_standing WHERE id = bill.id) <= 0 THEN 'paid'
             WHEN EXISTS (SELECT 1 FROM billing.payment y WHERE y.invoice_id = bill.id AND y.state = 'pending') THEN 'on its way' ELSE 'open' END AS state
         FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id JOIN billing.account a ON a.id = m.account_id
         JOIN people.person p ON p.id = a.person_id JOIN catalog.plan c ON c.id = m.plan_id
         LEFT JOIN LATERAL (SELECT i.id FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.membership_id = m.id AND l.period_start = d.first_day ORDER BY i.id DESC LIMIT 1) bill ON true
         WHERE m.club_id = $1 AND d.billed_by = 'harbor' AND d.created_at >= $3 AND ($4 <> 'people' OR EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = $5 AND h.person_id = p.id))
         ORDER BY lower(p.last_name), lower(p.first_name), d.first_day",
    )
    .bind(club)
    .bind(source)
    .bind(turn.switched_at)
    .bind(&turn.what)
    .bind(turn.id)
    .fetch_all(db)
    .await?)
}

/// Payers with a charge that has left Harbor and is not settled. It may be taken at any moment.
pub async fn open_charges(db: &mut PgConnection, club: Uuid, turn: Option<Uuid>) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT p.first_name || ' ' || p.last_name FROM billing.payment y JOIN billing.account a ON a.id = y.account_id JOIN people.person p ON p.id = a.person_id
         WHERE y.club_id = $1 AND y.state IN ('sent', 'unknown', 'pending') AND ($2::uuid IS NULL OR EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = $2 AND h.person_id = p.id)) ORDER BY 1",
    )
    .bind(club)
    .bind(turn)
    .fetch_all(db)
    .await?)
}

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

/// Every active payer of a club. One who pays with several is only `matched` when all of them are.
pub async fn payers(db: &mut PgConnection, club: Uuid, move_id: Uuid) -> Result<Vec<PayerReady>> {
    Ok(sqlx::query_as(
        "SELECT p.id AS person_id, p.first_name || ' ' || p.last_name AS name, CASE WHEN t.id IS NULL THEN 'missing' WHEN t.proof = 'matched' THEN 'matched' ELSE 'unproven' END AS state, t.label,
           r.reason, r.actor ->> 'name' AS reason_by
         FROM billing.account a JOIN people.person p ON p.id = a.person_id
         LEFT JOIN LATERAL (SELECT x.id, x.label, x.proof FROM memberships.membership m CROSS JOIN LATERAL billing.pays_with(m.id) w JOIN billing.payment_method x ON x.id = w.method_id
           WHERE m.account_id = a.id AND m.state <> 'ended' ORDER BY x.proof = 'matched' NULLS FIRST, x.id LIMIT 1) t ON true
         LEFT JOIN platform.move_reason r ON r.move_id = $2 AND r.about = 'payer' AND r.key = p.id::text AND r.ended_at IS NULL
         WHERE a.club_id = $1 AND EXISTS (SELECT 1 FROM memberships.membership m JOIN catalog.plan c ON c.id = m.plan_id WHERE m.account_id = a.id AND m.state <> 'ended'
           AND c.billing_cadence <> 'once' AND ((SELECT sum(l.amount_minor) FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.ends_on IS NULL) > 0
             OR EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.membership_id = m.id AND b.amount_minor > 0 AND (b.ends_on IS NULL OR b.ends_on >= current_date))))
         ORDER BY t.id IS NOT NULL, lower(p.last_name), lower(p.first_name), p.id",
    )
    .bind(club)
    .bind(move_id)
    .fetch_all(db)
    .await?)
}

/// One type of class at a club, and what comes along when Harbor takes it over.
#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct ClassKind {
    pub activity_id: Uuid,
    pub name: String,
    /// `there`, `here`, or empty for a club that never followed another system.
    pub runner: Option<String>,
    pub since: Option<DateTime<Utc>>,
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

/// Every type of class with something ahead, or a weekly time that goes on.
pub async fn classes(db: &mut PgConnection, club: Uuid, source: Option<&str>) -> Result<Vec<ClassKind>> {
    Ok(sqlx::query_as(
        "WITH ahead AS (SELECT * FROM bookings.session WHERE club_id = $1 AND starts_at > now() AND state = 'published' AND offering_id IS NULL),
           weekly AS (SELECT * FROM bookings.pattern WHERE club_id = $1 AND offering_id IS NULL AND (ends_on IS NULL OR ends_on >= current_date)),
           late AS (SELECT coalesce(t.target_id, s.activity_id) AS activity_id FROM platform.incoming_change c
             LEFT JOIN platform.import_record t ON t.source = c.source AND t.file = 'class_types' AND t.source_key = c.values ->> 'class_type_id'
             LEFT JOIN platform.import_record x ON x.source = c.source AND x.file = 'class_sessions' AND x.source_key = c.values ->> 'session_id'
             LEFT JOIN bookings.session s ON s.id = x.target_id WHERE c.club_id = $1 AND c.source = $2 AND c.settled_at IS NULL)
         SELECT a.id AS activity_id, a.name, platform.runner($1, 'classes', NULL, a.id) AS runner,
           (SELECT since FROM platform.run_by r WHERE r.club_id = $1 AND r.area = 'classes' AND (r.activity_id = a.id OR r.activity_id IS NULL) ORDER BY r.activity_id NULLS LAST LIMIT 1) AS since,
           (SELECT count(*) FROM weekly w WHERE w.activity_id = a.id) AS series, (SELECT count(*) FROM ahead s WHERE s.activity_id = a.id) AS sessions,
           (SELECT count(*) FROM ahead s WHERE s.activity_id = a.id AND NOT EXISTS (SELECT 1 FROM bookings.session_staff t WHERE t.session_id = s.id AND t.removed_at IS NULL)) AS without_coach,
           (SELECT count(*) FROM ahead s WHERE s.activity_id = a.id AND s.space_id IS NULL) AS without_room,
           coalesce((SELECT sum(s.taken) FROM ahead s WHERE s.activity_id = a.id), 0)::bigint AS booked, coalesce((SELECT sum(s.waiting) FROM ahead s WHERE s.activity_id = a.id), 0)::bigint AS waiting,
           (SELECT count(*) FROM late l WHERE l.activity_id = a.id) AS incoming
         FROM bookings.activity a WHERE a.id IN (SELECT activity_id FROM ahead UNION SELECT activity_id FROM weekly) ORDER BY lower(a.name), a.id",
    )
    .bind(club)
    .bind(source)
    .fetch_all(db)
    .await?)
}
