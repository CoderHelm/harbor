//! Whether a run left anybody out. It counts days from the memberships themselves and does not
//! use what the run worked out, so a mistake there cannot hide itself here.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, State};
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::ledger::PAYER;
use super::runs::Tally;
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

#[derive(Serialize, ToSchema)]
pub struct RunCheck {
    /// Every membership that runs on some day of the month. Each is in exactly one of the three lists.
    pub memberships: i64,
    /// Billed for the whole month: `paid`, `on_its_way`, or `invoiced` when it is paid later.
    pub billed: Vec<Tally>,
    /// Nothing to bill, for a reason: `frozen`, `free`, `paid_ahead`, or `billed_before` by another system.
    pub excused: Vec<Tally>,
    /// Somebody has to look at these.
    pub listed: Vec<LeftOver>,
}

#[derive(Serialize, ToSchema)]
pub struct LeftOver {
    pub membership_id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub plan: String,
    /// `not_billed`, `other_system` when nobody confirmed yet that Harbor charges this payer, `not_paid`, `unknown` when the provider never said what became of a charge, or `paid_too_much`.
    pub reason: String,
    /// The days of the month nobody was billed for.
    pub days: i64,
    pub amount_minor: i64,
    pub note: Option<String>,
}

#[derive(FromRow)]
struct Member {
    id: Uuid,
    account_id: Uuid,
    person_id: Option<Uuid>,
    payer: Option<String>,
    plan: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    billed_through: Option<NaiveDate>,
    frozen: bool,
    there: bool,
    note: Option<String>,
}

#[derive(FromRow)]
struct Stretch {
    membership_id: Uuid,
    first_day: NaiveDate,
    last_day: NaiveDate,
    billed_by: String,
    amount_minor: Option<i64>,
    invoiced_minor: i64,
    open_minor: i64,
    later: bool,
    moving: bool,
    unknown: bool,
    too_much: bool,
}

pub async fn check(db: &mut PgConnection, run: Uuid) -> Result<RunCheck> {
    let (club, first, last): (Uuid, NaiveDate, NaiveDate) = sqlx::query_as("SELECT club_id, period_start, period_end FROM billing.run WHERE id = $1")
        .bind(run)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(|| Error::not_found("billing run"))?;
    let members = format!(
        "SELECT m.id, m.account_id, a.person_id, {PAYER} AS payer, p.name AS plan, m.starts_on, m.ends_on, m.billed_through,
           m.state = 'frozen' OR EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND f.starts_on <= $3 AND (f.ends_on IS NULL OR f.ends_on >= $2)) AS frozen,
           coalesce(billing.harbor_from(m.id) > $3, false) AS there,
           (SELECT i.note FROM billing.run_item i WHERE i.run_id = $4 AND m.id = ANY(i.memberships) AND i.note IS NOT NULL LIMIT 1) AS note
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN catalog.plan p ON p.id = m.plan_id
         WHERE m.club_id = $1 AND m.starts_on <= $3 AND (m.ends_on IS NULL OR m.ends_on >= $2) ORDER BY payer, m.id"
    );
    let members: Vec<Member> = sqlx::query_as(fixed(members)).bind(club).bind(first).bind(last).bind(run).fetch_all(&mut *db).await?;
    let stretches: Vec<Stretch> = sqlx::query_as(
        "SELECT d.membership_id, d.first_day, d.last_day, d.billed_by, d.amount_minor, coalesce(x.total, 0)::bigint AS invoiced_minor, coalesce(x.open, 0)::bigint AS open_minor,
           coalesce(x.later, false) AS later, coalesce(x.moving, false) AS moving, coalesce(x.unknown, false) AS unknown, coalesce(x.too_much, false) AS too_much
         FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id
         LEFT JOIN LATERAL (
           SELECT sum(s.total_minor) AS total, sum(s.open_minor) AS open, bool_and(s.open_minor = 0 OR a.collect = 'invoice') AS later,
             bool_or(EXISTS (SELECT 1 FROM billing.payment p WHERE p.invoice_id = s.id AND p.state IN ('sent', 'pending'))) AS moving,
             bool_or(EXISTS (SELECT 1 FROM billing.payment p WHERE p.invoice_id = s.id AND p.state = 'unknown')) AS unknown,
             bool_or((SELECT coalesce(sum(p.taken_minor), 0) FROM billing.payment p WHERE p.invoice_id = s.id AND p.cause = 'run' AND p.state = 'paid') > s.total_minor) AS too_much
           FROM billing.invoice_standing s JOIN billing.account a ON a.id = s.account_id
           WHERE s.id IN (SELECT l.invoice_id FROM billing.invoice_line l WHERE l.membership_id = d.membership_id AND l.period_start = d.first_day)
         ) x ON true
         WHERE m.club_id = $1 ORDER BY d.membership_id, d.first_day",
    )
    .bind(club)
    .fetch_all(db)
    .await?;
    let mut by: HashMap<Uuid, Vec<Stretch>> = HashMap::new();
    for s in stretches {
        by.entry(s.membership_id).or_default().push(s);
    }
    let mut out = RunCheck { memberships: members.len() as i64, billed: Vec::new(), excused: Vec::new(), listed: Vec::new() };
    let (mut billed, mut excused) = (BTreeMap::new(), BTreeMap::new());
    for m in members {
        let known = by.get(&m.id).map(Vec::as_slice).unwrap_or_default();
        match place(&m, known, first, last) {
            Place::Billed(key, amount) => tally(&mut billed, key, amount),
            Place::Excused(key) => tally(&mut excused, key, 0),
            Place::Listed(reason, days, amount_minor) => out.listed.push(LeftOver {
                membership_id: m.id,
                account_id: m.account_id,
                person_id: m.person_id,
                payer: m.payer,
                plan: m.plan,
                reason: reason.into(),
                days,
                amount_minor,
                note: m.note,
            }),
        }
    }
    let listed = |all: BTreeMap<&str, (i64, i64)>| all.into_iter().map(|(key, (count, amount_minor))| Tally { key: key.into(), count, amount_minor }).collect();
    // A whole club may wait for its move, and must not hide whoever was really missed.
    out.listed.sort_by_key(|l| l.reason == "other_system");
    out.billed = listed(billed);
    out.excused = listed(excused);
    Ok(out)
}

fn tally<'a>(all: &mut BTreeMap<&'a str, (i64, i64)>, key: &'a str, amount: i64) {
    let t = all.entry(key).or_default();
    t.0 += 1;
    t.1 += amount;
}

#[derive(Debug, PartialEq)]
enum Place {
    Billed(&'static str, i64),
    Excused(&'static str),
    Listed(&'static str, i64, i64),
}

fn place(m: &Member, known: &[Stretch], first: NaiveDate, last: NaiveDate) -> Place {
    let (from, to) = (m.starts_on.max(first), m.ends_on.map_or(last, |e| e.min(last)));
    // Days before the first stretch on record are covered only as far as the membership is said to be paid.
    let ahead = |day: NaiveDate| m.billed_through.is_some_and(|b| day <= b) && known.first().is_none_or(|s| day < s.first_day);
    let covered = |day: NaiveDate| known.iter().any(|s| s.first_day <= day && day <= s.last_day) || ahead(day);
    let missing = from.iter_days().take_while(|d| *d <= to).filter(|d| !covered(*d)).count() as i64;
    if missing > 0 {
        return Place::Listed(if m.there { "other_system" } else { "not_billed" }, missing, 0);
    }
    let here: Vec<&Stretch> = known.iter().filter(|s| s.first_day <= to && s.last_day >= from).collect();
    let ours = || here.iter().filter(|s| s.billed_by == "harbor");
    let owed: i64 = ours().filter_map(|s| s.amount_minor).sum();
    let (invoiced, open) = (ours().map(|s| s.invoiced_minor).sum::<i64>(), ours().map(|s| s.open_minor).sum::<i64>());
    if ours().any(|s| s.amount_minor.unwrap_or(0) > 0 && s.invoiced_minor == 0) {
        return Place::Listed("not_billed", 0, owed);
    }
    if ours().any(|s| s.too_much) {
        return Place::Listed("paid_too_much", 0, invoiced);
    }
    if ours().any(|s| s.unknown) {
        return Place::Listed("unknown", 0, open);
    }
    if owed > 0 {
        return match (open, ours().all(|s| s.later || s.open_minor == 0), ours().all(|s| s.moving || s.open_minor == 0)) {
            (0, _, _) => Place::Billed("paid", owed),
            (_, true, _) => Place::Billed("invoiced", owed),
            (_, _, true) => Place::Billed("on_its_way", owed),
            _ => Place::Listed("not_paid", 0, open),
        };
    }
    Place::Excused(if here.iter().any(|s| s.billed_by != "harbor") {
        "billed_before"
    } else if here.is_empty() {
        "paid_ahead"
    } else if m.frozen {
        "frozen"
    } else {
        "free"
    })
}

/// Hold a run against every membership of the month: each was billed, had a reason not to be, or is listed.
#[utoipa::path(get, path = "/v1/billing/runs/{id}/check", operation_id = "checkBillingRun", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = RunCheck), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<RunCheck>> {
    caller.need("billing.read")?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    caller.need_at("billing.read", club.ok_or_else(|| Error::not_found("billing run"))?)?;
    Ok(Json(check(&mut *app.pool.acquire().await?, id).await?))
}
