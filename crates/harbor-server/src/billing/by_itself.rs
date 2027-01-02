//! The monthly run that starts by itself. Each club has a day and an hour on its own clock. Harbor works the month out
//! three days before, so that it can be looked at, and again at the hour. Then it bills, unless the sum cannot be trusted.
//!
//! Only a person switches this on. Everything that guards a run somebody started guards this one as well.

pub mod many;

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Days, Duration, Months, NaiveDate, TimeZone, Timelike, Utc};
use harbor_core::money;
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::owed::{self, month_of};
use super::payments::{may_charge, paid_there};
use super::refusals;
use super::runs::{self, NewItem, NewMonth, NewPayers, ONLY_IN_PART, Planned};
use super::said_paid::{self, ASKED, SAID_PAID};
use super::settings::{self, Club};
use super::slips::{NOTE, SHARES, SLIPS};
use super::{harbor, in_part, on_record};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, Done, all_done, audit, begin_change, etag, event, expected_version};
use crate::db::not_long;
use crate::error::{Error, Problem, Result, Sent};
use crate::moving_payments::nobody;
use crate::zones;

/// So long before its hour a month is worked out to be looked at.
const BEFORE: Duration = Duration::days(3);
/// A difference to last month counts only when it is more than so many usual bills. A few new members are no slip.
const BILLS: i64 = 10;
/// For so many months the members a club gains do not count, since every club begins with few.
const FIRST_MONTHS: i64 = 3;
/// How long until a month that could not be worked out is tried again.
const AGAIN: Duration = Duration::hours(1);
/// So often a payer who was set aside is tried again for the same reason, until something changed about them.
const IN_VAIN: usize = 3;

/// When a month is billed. An hour the clocks leave out is the next one there is, and one they repeat is the first.
pub fn due_at(month: NaiveDate, day: i32, hour: i32, zone: Zone) -> DateTime<Utc> {
    let day = month + Days::new((day.max(1) - 1) as u64);
    let mut local = day.and_time(chrono::NaiveTime::MIN) + Duration::hours(hour.into());
    // A country has left out a whole day before.
    for _ in 0..200 {
        if let Some(at) = zone.from_local_datetime(&local).earliest() {
            return at.with_timezone(&Utc);
        }
        local += Duration::minutes(15);
    }
    Utc.from_utc_datetime(&local)
}

/// What a club decided.
#[derive(FromRow)]
struct Kept {
    club_id: Uuid,
    day: i32,
    hour: i32,
    limit_percent: i32,
    bills: bool,
    decided_by: Value,
    decided_at: DateTime<Utc>,
    month: NaiveDate,
    once_at: Option<DateTime<Utc>>,
    paused_by: Option<Value>,
    paused_at: Option<DateTime<Utc>>,
    paused_why: Option<String>,
    looked_at: Option<DateTime<Utc>>,
    said_month: Option<NaiveDate>,
    said_late: Option<NaiveDate>,
    version: i32,
}

const KEPT: &str = "SELECT club_id, day, hour, limit_percent, bills, decided_by, decided_at, month, once_at, paused_by, paused_at, paused_why, looked_at, said_month, said_late, version FROM billing.by_itself WHERE club_id = ANY($1)";

async fn kept(db: &mut PgConnection, club: Uuid) -> Result<Option<Kept>> {
    Ok(sqlx::query_as(KEPT).bind([club]).fetch_optional(db).await?)
}

async fn zone(db: &mut PgConnection, club: Uuid) -> Result<Zone> {
    let name: String = sqlx::query_scalar("SELECT time_zone FROM platform.club WHERE id = $1").bind(club).fetch_one(db).await?;
    Ok(Zone::of_club(&name))
}

/// The months of each club, from the one it is there now, that a run has begun to bill, whoever started it.
async fn begun(db: &mut PgConnection, clubs: &[Uuid]) -> Result<HashMap<Uuid, Vec<NaiveDate>>> {
    let rows: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
        "SELECT club_id, period_start FROM billing.run WHERE club_id = ANY($1) AND kind = 'bill' AND rest_of IS NULL AND started_at IS NOT NULL AND state IN ('running', 'paused', 'done') AND period_start >= date_trunc('month', platform.today(club_id))::date",
    )
    .bind(clubs)
    .fetch_all(db)
    .await?;
    let mut begun = HashMap::<Uuid, Vec<NaiveDate>>::new();
    for (club, month) in rows {
        begun.entry(club).or_default().push(month);
    }
    Ok(begun)
}

async fn begun_at(db: &mut PgConnection, club: Uuid) -> Result<Vec<NaiveDate>> {
    Ok(begun(db, &[club]).await?.remove(&club).unwrap_or_default())
}

/// The first month from this one on that no run has begun to bill.
fn not_begun(begun: &[NaiveDate], from: NaiveDate) -> NaiveDate {
    let mut month = from;
    while begun.contains(&month) {
        month = month + Months::new(1);
    }
    month
}

/// The month to bill next and its hour. A month that went by is taken in by the run of this one, which looks one month back.
fn next(begun: &[NaiveDate], kept: &Kept, zone: Zone) -> (NaiveDate, DateTime<Utc>) {
    let this = month_of(Utc::now().with_timezone(&zone).date_naive()).0;
    let month = not_begun(begun, kept.month.max(this));
    let at = kept.once_at.filter(|_| month == kept.month).unwrap_or_else(|| due_at(month, kept.day, kept.hour, zone));
    (month, at)
}

/// A month whose day has passed and that no run has begun to bill, although Harbor bills the club by itself.
#[derive(Serialize, ToSchema)]
pub struct LateMonth {
    /// The first day of the month.
    pub month: NaiveDate,
    /// No run goes back that far any more.
    pub too_far: bool,
}

/// The months that Harbor should have billed by itself and that no run took, the oldest first. A run takes in the month before its own.
async fn late(db: &mut PgConnection, club: Uuid, kept: &Kept, zone: Zone) -> Result<Vec<LateMonth>> {
    let now = Utc::now();
    let this = month_of(now.with_timezone(&zone).date_naive()).0;
    // What another system billed before the club came back is not late.
    let open: Vec<NaiveDate> = sqlx::query_scalar(
        "SELECT DISTINCT g::date FROM billing.by_itself_time t
           LEFT JOIN platform.run_by b ON b.club_id = t.club_id AND b.area = 'payments' AND b.activity_id IS NULL
           CROSS JOIN LATERAL generate_series(greatest(t.from_month, date_trunc('month', b.charge_day)::date)::timestamp, least((t.until_month - interval '1 month')::date, $2)::timestamp, interval '1 month') g
         WHERE t.club_id = $1 AND NOT EXISTS (SELECT 1 FROM billing.run r WHERE r.club_id = $1 AND r.kind = 'bill' AND r.rest_of IS NULL AND r.started_at IS NOT NULL
           AND r.state IN ('running', 'paused', 'done') AND r.period_start IN (g::date, (g + interval '1 month')::date)) ORDER BY 1",
    )
    .bind(club)
    .bind(this)
    .fetch_all(db)
    .await?;
    let due = |month| kept.once_at.filter(|_| kept.bills && month == kept.month).unwrap_or_else(|| due_at(month, kept.day, kept.hour, zone));
    // The run of this month comes within the hour, unless billing is paused.
    let passed = |month: &NaiveDate| due(*month) <= now && (*month < this || kept.paused_at.is_some());
    Ok(open.into_iter().filter(passed).map(|month| LateMonth { month, too_far: month < this - Months::new(1) }).collect())
}

/// Says once for each month that its day passed without a run. Whoever paused it may have forgotten.
async fn say_late(tx: &mut PgConnection, club: Uuid) -> Result<Option<Say>> {
    let Some(plan) = kept(tx, club).await?.filter(|k| k.bills) else { return Ok(None) };
    if not_yet(tx, club).await?.is_some() {
        return Ok(None);
    }
    // Why Harbor paused it was just said. This is the reminder for whoever has not let it go on a day later.
    if plan.paused_why.is_some() && plan.paused_at > Some(Utc::now() - Duration::days(1)) {
        return Ok(None);
    }
    let zone = zone(tx, club).await?;
    let new = late(tx, club, &plan, zone).await?.into_iter().find(|l| plan.said_late.is_none_or(|said| l.month > said));
    let Some(LateMonth { month, .. }) = new else { return Ok(None) };
    let name: String =
        sqlx::query_scalar("UPDATE billing.by_itself b SET said_late = $2 FROM platform.club c WHERE b.club_id = $1 AND c.id = b.club_id RETURNING c.name")
            .bind(club)
            .bind(month)
            .fetch_one(tx)
            .await?;
    Ok(Some(Say::new("billing_waits", &name, month, None, LATE)))
}

/// What a club decided about the run that starts by itself, and what comes next.
#[derive(Serialize, ToSchema)]
pub struct BillingByItself {
    pub club_id: Uuid,
    /// None until somebody has decided.
    pub bills: Option<bool>,
    /// The day of the month, on the club's own clock.
    pub day: i32,
    /// The hour of that day, from 0 to 23.
    pub hour: i32,
    /// So far above last month, in percent, a run waits for a person.
    pub limit_percent: i32,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub paused_by: Option<String>,
    pub paused_at: Option<DateTime<Utc>>,
    /// Why, when Harbor paused it.
    pub paused_why: Option<String>,
    /// Why Harbor starts no run here: `other_system` when another system charges the members, or `first_run` when the first run
    /// since the club moved is still to be made by a person.
    pub not_yet: Option<String>,
    /// The first day of the month that is billed next, and when. It says what would come when nobody has decided.
    pub month: NaiveDate,
    pub next_at: DateTime<Utc>,
    /// Months whose day passed without a run, the oldest first.
    pub late: Vec<LateMonth>,
    pub version: i32,
}

fn why_not(there: bool, first: bool) -> Option<&'static str> {
    if there { Some("other_system") } else { first.then_some("first_run") }
}

/// Why Harbor starts nothing at a club, whatever was decided.
async fn not_yet(db: &mut PgConnection, club: Uuid) -> Result<Option<&'static str>> {
    // In a rehearsal the other system goes on charging.
    let (there, first): (bool, bool) =
        sqlx::query_as("SELECT NOT platform.billed_by_harbor($1, NULL), billing.first_run_due($1)").bind(club).fetch_one(db).await?;
    Ok(why_not(there, first))
}

pub(super) async fn about(db: &mut PgConnection, club: Uuid) -> Result<BillingByItself> {
    let zone = zone(db, club).await?;
    let not_yet = not_yet(db, club).await?.map(str::to_owned);
    let begun = begun_at(db, club).await?;
    let name = |v: &Value| v["name"].as_str().map(str::to_owned);
    Ok(match kept(db, club).await? {
        Some(k) => {
            let late = if not_yet.is_none() { late(db, club, &k, zone).await? } else { Vec::new() };
            let (month, next_at) = if k.bills { next(&begun, &k, zone) } else { upcoming(&begun, k.day, k.hour, zone) };
            BillingByItself {
                club_id: club,
                bills: Some(k.bills),
                day: k.day,
                hour: k.hour,
                limit_percent: k.limit_percent,
                decided_by: name(&k.decided_by),
                decided_at: Some(k.decided_at),
                paused_by: k.paused_by.as_ref().and_then(name),
                paused_at: k.paused_at,
                paused_why: k.paused_why,
                not_yet,
                month,
                next_at,
                late,
                version: k.version,
            }
        }
        None => {
            let (month, next_at) = upcoming(&begun, 1, 6, zone);
            BillingByItself {
                club_id: club,
                bills: None,
                day: 1,
                hour: 6,
                limit_percent: 25,
                decided_by: None,
                decided_at: None,
                paused_by: None,
                paused_at: None,
                paused_why: None,
                not_yet,
                month,
                next_at,
                late: Vec::new(),
                version: 0,
            }
        }
    })
}

/// The first month whose hour is still to come, for a club that switches this on now.
fn upcoming(begun: &[NaiveDate], day: i32, hour: i32, zone: Zone) -> (NaiveDate, DateTime<Utc>) {
    let now = Utc::now();
    let this = month_of(now.with_timezone(&zone).date_naive()).0;
    let from = if due_at(this, day, hour, zone) <= now { this + Months::new(1) } else { this };
    let month = not_begun(begun, from);
    (month, due_at(month, day, hour, zone))
}

/// Whether Harbor bills this club by itself, and when it does so next.
#[utoipa::path(get, path = "/v1/clubs/{id}/billing/by-itself", operation_id = "readBillingByItself", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = BillingByItself), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need_at("billing.read", id)?;
    let mut db = app.pool.acquire().await?;
    settings::as_it_is(&mut db, id).await?;
    let found = about(&mut db, id).await?;
    Ok(([(header::ETAG, etag(found.version)?)], Json(found)).into_response())
}

/// Only the fields you send are changed.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct DecideByItself {
    /// Whether Harbor bills this club every month and charges the cards and bank accounts on file, without anybody starting it.
    pub bills: Option<bool>,
    /// From 1 to 28.
    pub day: Option<i32>,
    /// From 0 to 23.
    pub hour: Option<i32>,
    /// From 1 to 1000.
    pub limit_percent: Option<i32>,
}

/// What would hold at a club once this is decided.
struct Chosen {
    day: i32,
    hour: i32,
    bills: bool,
    month: NaiveDate,
    /// The month that waits keeps this hour, once.
    once_at: Option<DateTime<Utc>>,
    next_at: DateTime<Utc>,
}

/// Saves nothing, so that a choice can be shown before it is made.
fn chosen(before: Option<&Kept>, body: &DecideByItself, zone: Zone, begun: &[NaiveDate]) -> Result<Chosen> {
    let within = |field: &str, n: Option<i32>, from: i32, to: i32| {
        if n.is_some_and(|n| !(from..=to).contains(&n)) { Err(Error::invalid(field, format!("Choose between {from} and {to}."))) } else { Ok(()) }
    };
    within("day", body.day, 1, 28)?;
    within("hour", body.hour, 0, 23)?;
    within("limit_percent", body.limit_percent, 1, 1000)?;
    let (day, hour) = (body.day.or(before.map(|k| k.day)).unwrap_or(1), body.hour.or(before.map(|k| k.hour)).unwrap_or(6));
    let bills = body.bills.or(before.map(|k| k.bills)).unwrap_or(false);
    let (month, once_at, next_at) = match before.filter(|k| k.bills && bills) {
        Some(k) => {
            // A month that waits for its hour keeps it when the new one has passed, so that no choice of a day bills at once.
            let (month, at) = next(begun, k, zone);
            let due = due_at(month, day, hour, zone);
            if due <= Utc::now() { (month, Some(at), at) } else { (month, None, due) }
        }
        None => {
            let (month, at) = upcoming(begun, day, hour, zone);
            (month, None, at)
        }
    };
    Ok(Chosen { day, hour, bills, month, once_at, next_at })
}

/// Writes down what a person decided. Whoever calls this has asked for a fresh sign in.
pub(crate) async fn decide(tx: &mut PgConnection, club: Uuid, body: &DecideByItself, actor: &Value) -> Result<BillingByItself> {
    hold(tx, &[club]).await?;
    let zone = zone(tx, club).await?;
    let before = kept(tx, club).await?;
    let to = chosen(before.as_ref(), body, zone, &begun_at(tx, club).await?)?;
    write(tx, &[Decided { club, zone, before, to }], body.limit_percent, actor, None).await?;
    about(tx, club).await
}

/// What a person decided about one club.
struct Decided {
    club: Uuid,
    zone: Zone,
    before: Option<Kept>,
    to: Chosen,
}

/// Writes it down for all of them with one statement each, however many they are. `part_of` is the same for all clubs that were
/// decided about at once.
async fn write(tx: &mut PgConnection, all: &[Decided], limit_percent: Option<i32>, actor: &Value, part_of: Option<Uuid>) -> Result<()> {
    let clubs: Vec<Uuid> = all.iter().map(|d| d.club).collect();
    let now_holds: Vec<(Uuid, i32, i32)> = sqlx::query_as(
        "INSERT INTO billing.by_itself AS b (club_id, day, hour, limit_percent, bills, decided_by, month, once_at)
           SELECT club, day, hour, coalesce($7, 25), bills, $8, month, once_at FROM unnest($1::uuid[], $2::int[], $3::int[], $4::bool[], $5::date[], $6::timestamptz[]) x (club, day, hour, bills, month, once_at)
         ON CONFLICT (club_id) DO UPDATE SET day = excluded.day, hour = excluded.hour, limit_percent = coalesce($7, b.limit_percent), bills = excluded.bills,
           decided_by = CASE WHEN b.bills = excluded.bills THEN b.decided_by ELSE excluded.decided_by END, decided_at = CASE WHEN b.bills = excluded.bills THEN b.decided_at ELSE now() END,
           month = excluded.month, once_at = excluded.once_at, version = b.version + 1, updated_at = now()
         RETURNING club_id, limit_percent, version",
    )
    .bind(&clubs)
    .bind(all.iter().map(|d| d.to.day).collect::<Vec<_>>())
    .bind(all.iter().map(|d| d.to.hour).collect::<Vec<_>>())
    .bind(all.iter().map(|d| d.to.bills).collect::<Vec<_>>())
    .bind(all.iter().map(|d| d.to.month).collect::<Vec<_>>())
    .bind(all.iter().map(|d| d.to.once_at).collect::<Vec<_>>())
    .bind(limit_percent)
    .bind(actor)
    .fetch_all(&mut *tx)
    .await?;
    let now_holds: HashMap<Uuid, (i32, i32)> = now_holds.into_iter().map(|(club, limit, version)| (club, (limit, version))).collect();
    let (mut began, mut ended, mut done) = ((Vec::new(), Vec::new()), (Vec::new(), Vec::new()), Vec::new());
    for Decided { club, zone, before, to } in all {
        let what = match (before.as_ref().filter(|k| k.bills), to.bills) {
            (Some(k), false) => {
                // This month belongs to the time that ends when its day has passed.
                let this = month_of(Utc::now().with_timezone(zone).date_naive()).0;
                ended.0.push(*club);
                ended.1.push(if due_at(this, k.day, k.hour, *zone) <= Utc::now() { this + Months::new(1) } else { this });
                "billing_by_itself.off"
            }
            (None, true) => {
                began.0.push(*club);
                began.1.push(to.month);
                "billing_by_itself.on"
            }
            _ => "billing_by_itself.changed",
        };
        let (limit_percent, version) = now_holds[club];
        let was = before.as_ref().map(|k| json!({ "bills": k.bills, "day": k.day, "hour": k.hour, "limit_percent": k.limit_percent }));
        let mut is = json!({ "bills": to.bills, "day": to.day, "hour": to.hour, "limit_percent": limit_percent });
        if let Some(part) = part_of {
            is["part_of"] = json!(part);
        }
        done.push(Done { what, subject: *club, version, before: was, after: Some(is) });
    }
    if !ended.0.is_empty() {
        sqlx::query(
            "UPDATE billing.by_itself_time t SET until_month = greatest(t.from_month, x.until) FROM unnest($1::uuid[], $2::date[]) x (club, until) WHERE t.club_id = x.club AND t.until_month IS NULL",
        )
        .bind(ended.0)
        .bind(ended.1)
        .execute(&mut *tx)
        .await?;
    }
    if !began.0.is_empty() {
        sqlx::query(
            "INSERT INTO billing.by_itself_time (club_id, from_month) SELECT * FROM unnest($1::uuid[], $2::date[]) ON CONFLICT (club_id, from_month) DO UPDATE SET until_month = NULL",
        )
        .bind(began.0)
        .bind(began.1)
        .execute(&mut *tx)
        .await?;
    }
    all_done(tx, actor, "club", done).await
}

/// Decide whether Harbor bills this club every month by itself, on which day, and when it has to ask. Needs a person who signed in
/// within the last ten minutes, and `If-Match` with the version you read, which is 0 before anybody has decided.
#[utoipa::path(put, path = "/v1/clubs/{id}/billing/by-itself", operation_id = "decideBillingByItself", tag = "Billing", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = DecideByItself,
    responses((status = 200, body = BillingByItself), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn set(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<DecideByItself>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    caller.need_at("settings.manage", id)?;
    caller.proved_person()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/clubs/{id}/billing/by-itself {expected}"));
    let tx = &mut change.tx;
    hold(tx, &[id]).await?;
    if about(tx, id).await?.version != expected {
        return Err(Error::stale());
    }
    if body.bills == Some(true) && not_yet(tx, id).await? == Some("other_system") {
        return Err(Error::conflict("Another system charges the members of this club. You decide this when you let Harbor charge them."));
    }
    let after = decide(tx, id, &body, &caller.actor()).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ByItselfAction {
    /// `pause` or `go_on`. Only a person who signed in within the last ten minutes lets it go on.
    pub action: String,
}

/// Pause the billing that starts by itself, or let it go on. While it is paused Harbor starts no run for this club. A run that has
/// started is paused on its own.
#[utoipa::path(post, path = "/v1/clubs/{id}/billing/by-itself", operation_id = "pauseBillingByItself", tag = "Billing", params(("id" = Uuid, Path)), request_body = ByItselfAction,
    responses((status = 200, body = BillingByItself), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn act(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ByItselfAction>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    let Json(body) = body?;
    let pause = match body.action.as_str() {
        "pause" => true,
        "go_on" => false,
        _ => return Err(Error::invalid("action", "Choose pause or go_on.")),
    };
    if !pause {
        caller.proved_person()?;
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{id}/billing/by-itself"));
    let tx = &mut change.tx;
    hold(tx, &[id]).await?;
    let now = kept(tx, id).await?.filter(|k| k.bills).ok_or_else(|| Error::conflict("Harbor does not bill this club by itself."))?;
    let actor = caller.actor();
    if pause != now.paused_at.is_some() {
        sqlx::query(
            "UPDATE billing.by_itself SET paused_by = CASE WHEN $2 THEN $3::jsonb END, paused_at = CASE WHEN $2 THEN now() END, paused_why = NULL, version = version + 1, updated_at = now() WHERE club_id = $1",
        )
        .bind(id)
        .bind(pause)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
        if !pause {
            on_record::let_go(tx, id).await?;
        }
        let what = if pause { "billing_by_itself.paused" } else { "billing_by_itself.resumed" };
        audit(tx, &actor, what, ("club", id), None, None, None).await?;
        event(tx, &actor, what, ("club", id), now.version + 1, json!({})).await?;
    }
    let after = about(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}

/// Whoever decides, and the regular work, take turns at a club. The settings of the club are what a new run takes first as well.
/// Many are taken in one order, so that two who decide at once wait for each other and never both.
pub(super) async fn hold(tx: &mut PgConnection, clubs: &[Uuid]) -> Result<()> {
    settings::begin(tx, clubs).await?;
    let held = sqlx::query("SELECT club_id FROM billing.club_settings WHERE club_id = ANY($1) ORDER BY club_id FOR UPDATE").bind(clubs).execute(tx).await?;
    if held.rows_affected() < clubs.len() as u64 { Err(Error::not_found("club")) } else { Ok(()) }
}

/// Something a person has to hear of. On AWS it becomes an email, and it is written once. It names the club and the month, and
/// no member.
struct Say {
    alarm: &'static str,
    club: String,
    month: NaiveDate,
    run: Option<Uuid>,
    how_many: i64,
    /// What happened, and what to do.
    words: &'static str,
}

impl Say {
    fn new(alarm: &'static str, club: &str, month: NaiveDate, run: Option<Uuid>, words: &'static str) -> Self {
        Self { alarm, club: club.to_owned(), month, run, how_many: 1, words }
    }

    fn out(self, app: &App) {
        let month = self.month.format("%B %Y").to_string();
        tracing::error!(alarm = self.alarm, club = self.club, month, how_many = self.how_many, run = ?self.run, team = ?app.team_id(), "{}", self.words);
    }
}

const STOPPED: &str = "Harbor did not start this billing run. Open it under Billing runs, read why, and then start it or put right what it names.";
const PAUSED: &str = "This billing run paused. Open it under Billing runs, read why, and then let it go on.";
const NOT_WORKED_OUT: &str =
    "This month could not be worked out, so nobody is billed yet. Harbor tries again every hour. If it goes on, look at the log of the worker.";
const APPROVE: &str = "This billing run waits until somebody approves it. Open it under Billing runs.";
const LEFT_OUT: &str = "A billing run left out some payers. Open Billing runs, and look at them under Needs attention.";
const ASKS: &str = "A price or a bill in the next billing run is far above the usual, or the files of the other system say that days are paid, or that system billed a part of a month. Open it under Billing runs, and say what is right. Until then nobody is charged for it.";
const BELOW: &str = "This billing run came to far less than the month before. Open it under Billing runs, and see whether anybody is missing.";
const FIRST: &str = "The first billing run after the move is not made yet, so nobody at this club is billed. Open Billing runs, work the month out and bill a small group first.";
const ONLY_LOOKED: &str = "Harbor looked by itself whether anybody has to pay this month. A person makes the first run of this club.";
const IN_THE_WAY: &str = "The month cannot be billed, because another billing run stands paused. Open it under Billing runs, and finish it.";
const STOOD_STILL_ALARM: &str = "The database was put back to an earlier state in the middle of a billing run, so the run paused. Compare the payments with your payment provider, and then let it go on under Billing runs.";
const LATE: &str = "The day of this month has passed, and no billing run has billed it. Open Billing runs, and let billing go on when it is paused.";
const HELD_BACK: &str = "The database was put back to an earlier state, so nobody is charged what earlier billing runs held back. Compare the payments with your payment provider. The next billing run pauses and asks a person before anybody is charged.";
const PUT_BACK: &str = "The database was put back to an earlier state, so no billing starts by itself. Compare the payments with your payment provider, and then let it go on under Billing runs.";

/// Goes through every club that is billed by itself. One club's trouble does not hold up another's.
pub async fn look(app: &App) -> Result<()> {
    let clubs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT b.club_id FROM billing.by_itself b JOIN platform.club c ON c.id = b.club_id WHERE b.bills AND c.state <> 'closed' ORDER BY b.club_id",
    )
    .fetch_all(&app.pool)
    .await?;
    let mut failed = None;
    for club in clubs {
        if let Err(e) = Box::pin(at(app, club)).await {
            tracing::error!(%club, error = %e, "the billing of a club that starts by itself could not be looked at");
            failed = Some(e);
        }
    }
    // What is far above the usual is asked about as soon as it is worked out, so that it is answered before the hour.
    let asks: Vec<(Uuid, String, NaiveDate, i64)> = sqlx::query_as(
        "UPDATE billing.run r SET asked_at = now() FROM platform.club c, LATERAL (SELECT r2.id, count(*) AS n FROM billing.run r2 JOIN billing.run_item i ON i.run_id = r2.id
             WHERE r2.club_id = c.id AND r2.by_itself AND r2.state = 'ready' AND r2.asked_at IS NULL AND r2.due_at > now() AND i.group_no > 0 AND (i.odd && '{large,raised}' AND i.confirmed_at IS NULL OR i.account_id = ANY(ARRAY(SELECT h.account_id FROM billing.held_by_question h WHERE h.club_id = c.id)) OR cardinality(i.in_part) > 0) GROUP BY 1) f
         WHERE r.id = f.id AND r.asked_at IS NULL RETURNING r.id, c.name, r.period_start, f.n",
    )
    .fetch_all(&app.pool)
    .await?;
    for (run, club, month, how_many) in asks {
        Say { how_many, ..Say::new("billing_waits", &club, month, Some(run), ASKS) }.out(app);
    }
    // A run that paused because of trouble, and one that reached its end without a few payers.
    let sql = format!(
        "WITH found AS (
           SELECT r.id, c.name, o.n FROM billing.run r JOIN platform.club c ON c.id = r.club_id
           CROSS JOIN LATERAL (SELECT count(*) AS n FROM billing.run_item i WHERE i.run_id = r.id AND (i.tries > 0 AND (i.state = 'held' OR i.held_back) OR i.state = 'held' AND (i.odd && {SLIPS} OR i.note = $1) OR cardinality(i.in_part) > 0)) o
           WHERE r.by_itself AND r.told_at IS NULL AND (r.state = 'paused' AND r.failure IS NOT NULL AND NOT r.refused OR r.state = 'done' AND r.rest_of IS NULL AND r.finished_at > now() - interval '2 days' AND o.n > 0))
         UPDATE billing.run r SET told_at = now() FROM found f WHERE r.id = f.id AND r.told_at IS NULL RETURNING r.id, f.name, r.period_start, r.state, f.n"
    );
    let told: Vec<(Uuid, String, NaiveDate, String, i64)> = sqlx::query_as(crate::db::fixed(sql)).bind(SAID_PAID).fetch_all(&app.pool).await?;
    for (run, club, month, state, left_out) in told {
        if state == "paused" {
            Say::new("billing_stopped", &club, month, Some(run), PAUSED).out(app);
        } else {
            Say { how_many: left_out, ..Say::new("billing_waits", &club, month, Some(run), LEFT_OUT) }.out(app);
        }
    }
    failed.map_or(Ok(()), Err)
}

/// As soon as a month is worked out, so that nobody waits for the next look.
pub async fn worked_out(app: &App, run: Uuid) -> Result<()> {
    let club: Option<Uuid> =
        sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1 AND by_itself AND state = 'ready'").bind(run).fetch_optional(&app.pool).await?;
    match club {
        Some(club) => Box::pin(at(app, club)).await,
        None => Ok(()),
    }
}

/// Does what is due at one club: works the month out, or starts it.
async fn at(app: &App, club: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    // Another one who looks at this moment does the same, so this one has nothing to do. Whoever decides something or makes a run
    // takes the same row, and Harbor looks again a little later.
    let mine: Option<Uuid> =
        sqlx::query_scalar("SELECT club_id FROM billing.club_settings WHERE club_id = $1 FOR UPDATE SKIP LOCKED").bind(club).fetch_optional(&mut *tx).await?;
    if mine.is_none() {
        return Ok(());
    }
    let late = say_late(&mut tx, club).await?;
    let does = Box::pin(what_is_due(app, &mut tx, club)).await?;
    super::stops::here().await;
    tx.commit().await?;
    super::stops::here().await;
    app.publish().await;
    for say in late.into_iter().chain(does.say) {
        say.out(app);
    }
    if let Some(job) = does.job {
        app.start(job).await?;
    }
    Ok(())
}

#[derive(Default)]
struct Does {
    job: Option<Job>,
    say: Option<Say>,
}

#[derive(FromRow)]
struct Live {
    id: Uuid,
    state: String,
    by_itself: bool,
    rest_of: Option<Uuid>,
    period_start: NaiveDate,
    previewed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    needs_approval: bool,
    approved: bool,
    told_at: Option<DateTime<Utc>>,
    reminded_at: Option<DateTime<Utc>>,
}

async fn what_is_due(app: &App, tx: &mut PgConnection, id: Uuid) -> Result<Does> {
    let nothing = Does::default;
    let Some(plan) = kept(tx, id).await?.filter(|k| k.bills && k.paused_at.is_none()) else { return Ok(nothing()) };
    let club = match settings::to_bill(tx, id).await {
        Ok(club) => club,
        // Its hour is not certain either. There is an alarm about that, and the month is billed as soon as it is.
        Err(Error::Told(p)) if p.kind == zones::UNSURE => return Ok(nothing()),
        Err(e) => return Err(e),
    };
    let zone = zone(tx, id).await?;
    let now = Utc::now();
    // Another system may have charged and stopped without anybody saying who does it now. That one is not passed over in silence.
    let not_yet = not_yet(tx, id).await?;
    let unclear = match not_yet {
        Some("other_system") => !nobody::found(tx, Some(&[id])).await?.is_empty(),
        _ => !sqlx::query_scalar::<_, bool>("SELECT platform.harbor_began($1, NULL)").bind(id).fetch_one(&mut *tx).await?,
    };
    if not_yet == Some("other_system") && !unclear {
        return Ok(nothing());
    }
    let (month, due) = next(&begun_at(tx, id).await?, &plan, zone);
    let early = now < due;
    let first = not_yet == Some("first_run");
    if first && early {
        return Ok(nothing());
    }
    if month != plan.month {
        sqlx::query("UPDATE billing.by_itself SET month = $2, once_at = NULL, updated_at = now() WHERE club_id = $1")
            .bind(id)
            .bind(month)
            .execute(&mut *tx)
            .await?;
    }
    let live: Option<Live> = sqlx::query_as(
        "SELECT id, state, by_itself, rest_of, period_start, previewed_at, created_at, needs_approval, approved_by IS NOT NULL AS approved, told_at, reminded_at FROM billing.run
         WHERE club_id = $1 AND kind = 'bill' AND state IN ('previewing', 'ready', 'running', 'paused') FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if first {
        // Harbor looks whether anybody has to pay at all. A month with nothing to bill ends by itself, and any other one is a person's.
        // What was worked out before somebody let it charge says nothing about that.
        let began: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT max(charge_from) FROM platform.run_by WHERE club_id = $1 AND area = 'payments'").bind(id).fetch_one(&mut *tx).await?;
        return match live {
            Some(l) if l.state == "previewing" || l.state == "running" => Ok(nothing()),
            Some(l) if l.by_itself && l.state == "ready" && l.period_start == month && l.previewed_at >= Some(due).max(began) => {
                start(app, tx, &club, &plan, l, unclear, true).await
            }
            _ if plan.said_month == Some(month) => Ok(nothing()),
            Some(l) if l.state != "ready" || (!l.by_itself && !comes_to_nothing(tx, l.id).await?) => in_the_way(tx, &club, &plan, month, None, FIRST).await,
            _ => afresh(tx, &club, month, due).await,
        };
    }
    match live {
        // Harbor never lets a paused run go on. Whoever paused it has to look, or whoever is told of the trouble.
        Some(l) if l.state == "paused" && !early && l.told_at.is_none() => in_the_way(tx, &club, &plan, month, Some(l.id), IN_THE_WAY).await,
        Some(l) if l.state != "ready" => Ok(nothing()),
        Some(l) if l.by_itself && l.rest_of.is_some() && early => start(app, tx, &club, &plan, l, unclear, false).await,
        Some(l) if l.by_itself && l.rest_of.is_none() && l.period_start == month && (early || l.approved || l.previewed_at >= Some(due)) => {
            if early {
                Ok(nothing())
            } else {
                start(app, tx, &club, &plan, l, unclear, false).await
            }
        }
        // Somebody is looking at a month they asked for. A day later Harbor goes on without them.
        Some(l) if early || (!l.by_itself && l.created_at >= due.max(now - Duration::days(1))) => Ok(nothing()),
        None if early && now < due - BEFORE => rest(tx, &club, &plan, zone).await,
        _ => afresh(tx, &club, month, due).await,
    }
}

/// Whether nobody in a run has anything to pay or gets anything back.
async fn comes_to_nothing(db: &mut PgConnection, run: Uuid) -> Result<bool> {
    let sql = "SELECT NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = $1 AND (total_minor <> 0 OR net_minor <> 0 OR credit_minor <> 0))";
    Ok(sqlx::query_scalar(sql).bind(run).fetch_one(db).await?)
}

/// Says once a month that something keeps its run from starting.
async fn in_the_way(tx: &mut PgConnection, club: &Club, plan: &Kept, month: NaiveDate, run: Option<Uuid>, words: &'static str) -> Result<Does> {
    if plan.said_month == Some(month) {
        return Ok(Does::default());
    }
    sqlx::query("UPDATE billing.by_itself SET said_month = $2 WHERE club_id = $1").bind(club.id).bind(month).execute(tx).await?;
    Ok(Does { job: None, say: Some(Say::new("billing_stopped", &club.name, month, run, words)) })
}

/// Works a month out anew.
async fn afresh(tx: &mut PgConnection, club: &Club, month: NaiveDate, due: DateTime<Utc>) -> Result<Does> {
    let failed: Option<(Uuid, DateTime<Utc>, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT id, updated_at, told_at FROM (SELECT id, updated_at, told_at, state FROM billing.run WHERE club_id = $1 AND by_itself AND rest_of IS NULL AND period_start = $2 ORDER BY created_at DESC, id DESC LIMIT 1) r WHERE state = 'failed'",
    )
    .bind(club.id)
    .bind(month)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((run, at, told)) = failed {
        if told.is_none() && Utc::now() >= due {
            sqlx::query("UPDATE billing.run SET told_at = now() WHERE id = $1").bind(run).execute(&mut *tx).await?;
            let say = Say::new("billing_stopped", &club.name, month, Some(run), NOT_WORKED_OUT);
            return Ok(Does { say: Some(say), job: None });
        }
        // Before its hour nobody waits for it.
        if at > Utc::now() - if Utc::now() < due { Duration::days(1) } else { AGAIN } {
            return Ok(Does::default());
        }
    }
    let told_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT max(told_at) FROM billing.run WHERE club_id = $1 AND by_itself AND rest_of IS NULL AND period_start = $2 AND started_at IS NULL",
    )
    .bind(club.id)
    .bind(month)
    .fetch_one(&mut *tx)
    .await?;
    let new = NewMonth { month, compare: false, needs_approval: false, by_itself: Some(Planned { due_at: due, rest_of: None, told_at }) };
    let run = runs::begin(tx, club, &new, &harbor()).await?;
    Ok(Does { job: Some(Job::Preview(run)), say: None })
}

/// Bills whoever was set aside this month and can be billed now, at most once a day.
async fn rest(tx: &mut PgConnection, club: &Club, plan: &Kept, zone: Zone) -> Result<Does> {
    let now = Utc::now();
    let lately = now - Duration::hours(20);
    if plan.looked_at.is_some_and(|at| at > lately) || (now.with_timezone(&zone).hour() as i32) < plan.hour {
        return Ok(Does::default());
    }
    let month = month_of(club.today).0;
    let of: Option<(Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT coalesce(rest_of, id), finished_at FROM billing.run r WHERE club_id = $1 AND kind = 'bill' AND state = 'done' AND period_start = $2 AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state = 'held') ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(club.id)
    .bind(month)
    .fetch_optional(&mut *tx)
    .await?;
    // A run that has just set somebody aside tried several times. The next try is a day later.
    let Some((of, _)) = of.filter(|(_, at)| at.is_none_or(|at| at <= lately)) else { return Ok(Does::default()) };
    sqlx::query("UPDATE billing.by_itself SET looked_at = now() WHERE club_id = $1").bind(club.id).execute(&mut *tx).await?;
    let all = Box::pin(runs::work_out(tx, club, month, false, NewPayers::Named)).await?;
    if only_the_rest(tx, club, month, all).await?.is_empty() {
        return Ok(Does::default());
    }
    let new = NewMonth { month, compare: false, needs_approval: false, by_itself: Some(Planned { due_at: now, rest_of: Some(of), told_at: None }) };
    let run = runs::begin(tx, club, &new, &harbor()).await?;
    Ok(Does { job: Some(Job::Preview(run)), say: None })
}

/// Of a month that was worked out, the payers a run of it set aside, when nothing stands in their way any more. Payers who share a
/// membership stay together.
pub(super) async fn only_the_rest(db: &mut PgConnection, club: &Club, month: NaiveDate, all: Vec<NewItem>) -> Result<Vec<NewItem>> {
    let aside: HashSet<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT i.account_id FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND r.kind = 'bill' AND r.state = 'done' AND r.period_start = $2 AND i.state = 'held'",
    )
    .bind(club.id)
    .bind(month)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    let given_up = in_vain(db, club.id, month).await?;
    let mut groups: HashMap<i32, Vec<NewItem>> = HashMap::new();
    for item in all {
        // Whoever only had a bill last month has no group.
        if item.group_no > 0 {
            groups.entry(item.group_no).or_default().push(item);
        }
    }
    let mut out = Vec::new();
    for (_, items) in groups {
        if items.iter().any(|i| given_up.contains(&i.account_id))
            || !items.iter().any(|i| aside.contains(&i.account_id))
            || items.iter().all(|i| i.total_minor == 0)
            || items.iter().any(|i| i.net_minor < 0)
            // A person has to say first that the amount is right.
            || items.iter().any(|i| i.odd.contains(&"large") || i.odd.contains(&"raised"))
        {
            continue;
        }
        let mut free = true;
        for i in &items {
            free = free && may_charge(db, i.account_id).await? && !paid_there(db, i.account_id).await?;
        }
        if free {
            out.extend(items);
        }
    }
    Ok(out)
}

/// Payers who were set aside again and again for the same reason. A change to them, to their memberships or to the club may have
/// settled it, so only what was tried since the last one counts.
async fn in_vain(db: &mut PgConnection, club: Uuid, month: NaiveDate) -> Result<HashSet<Uuid>> {
    let tries: Vec<(Uuid, Option<Uuid>, Vec<Uuid>, Option<String>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT i.account_id, a.person_id, i.memberships, i.note, i.updated_at FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id JOIN billing.account a ON a.id = i.account_id
         WHERE r.club_id = $1 AND r.kind = 'bill' AND r.state = 'done' AND r.rest_of IS NOT NULL AND r.period_start = $2 AND i.state = 'held' ORDER BY i.updated_at DESC, i.id DESC",
    )
    .bind(club)
    .bind(month)
    .fetch_all(&mut *db)
    .await?;
    let mut of: HashMap<Uuid, Vec<_>> = HashMap::new();
    for t in tries {
        of.entry(t.0).or_default().push(t);
    }
    let mut out = HashSet::new();
    for (account, tries) in of {
        // The newest ones, as long as the reason is the same.
        let same: Vec<_> = tries.iter().take_while(|t| t.3 == tries[0].3).take(IN_VAIN).collect();
        if same.len() < IN_VAIN {
            continue;
        }
        let mut about = vec![account, club];
        about.extend(same.iter().flat_map(|t| t.2.iter().copied().chain(t.1)));
        let changed: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.audit_log WHERE occurred_at > $1 AND (subject_id = ANY($2) OR person_id = ANY($2)))")
                .bind(same[IN_VAIN - 1].4)
                .bind(about)
                .fetch_one(&mut *db)
                .await?;
        if !changed {
            out.insert(account);
        }
    }
    Ok(out)
}

/// Starts a run that is worked out, or says why not.
async fn start(app: &App, tx: &mut PgConnection, club: &Club, plan: &Kept, run: Live, unclear: bool, first: bool) -> Result<Does> {
    // The regular work finishes the import, and the run starts after it.
    if sqlx::query_scalar("SELECT platform.import_open($1)").bind(club.id).fetch_one(&mut *tx).await? {
        return Ok(Does::default());
    }
    let nothing = comes_to_nothing(tx, run.id).await?;
    if first && !nothing {
        sqlx::query("UPDATE billing.run SET stopped = $2 WHERE id = $1").bind(run.id).bind(ONLY_LOOKED).execute(&mut *tx).await?;
        runs::goes_to(tx, run.id, "dropped", "billing_run.dropped", &harbor(), Some(json!({ "reason": ONLY_LOOKED }))).await?;
        return in_the_way(tx, club, plan, run.period_start, None, FIRST).await;
    }
    let sums = sums(tx, club, run.id).await?;
    if run.rest_of.is_some() && sums.payers == 0 {
        runs::goes_to(tx, run.id, "dropped", "billing_run.dropped", &harbor(), None).await?;
        return Ok(Does::default());
    }
    let mut why = Vec::new();
    if unclear {
        why.push("Nobody has confirmed that the system before Harbor stopped charging these members.".to_owned());
    }
    if sums.unexplained > 0 {
        why.push(format!("For {} no reason explains the difference to last month.", many(sums.unexplained, "payer")));
    }
    if let Some(no) = refusals::no_way(app, tx, run.id).await? {
        why.push(no);
    }
    let far = if run.rest_of.is_none() { sums.far(plan.limit_percent) } else { 0 };
    // Whoever approved it has seen how much it is.
    if far > 0 && !run.approved {
        why.push(format!(
            "It comes to {} more than last month, {far} percent{}. The limit is {} percent.",
            sums.amount(sums.counted),
            sums.aside(),
            plan.limit_percent
        ));
    }
    if let (false, true, Some((was, is))) = (run.approved, run.rest_of.is_none(), sums.tax_jumps()) {
        let percent = |points: i64| format!("{}.{} percent", points / 100, points % 100 / 10);
        let before = was.map(|was| format!(" Last month it was {}.", percent(was))).unwrap_or_default();
        why.push(format!("Tax adds {} to the bills.{before} Check the tax rates.", percent(is)));
    }
    if !why.is_empty() {
        let first = run.told_at.is_none();
        let version: i32 = sqlx::query_scalar(
            "UPDATE billing.run SET stopped = $2, told_at = coalesce(told_at, now()), version = version + CASE WHEN stopped IS DISTINCT FROM $2 THEN 1 ELSE 0 END WHERE id = $1 RETURNING version",
        )
        .bind(run.id)
        .bind(why.join("\n"))
        .fetch_one(&mut *tx)
        .await?;
        if !first {
            return Ok(Does::default());
        }
        event(tx, &harbor(), "billing_run.stopped", ("billing_run", run.id), version, json!({})).await?;
        return Ok(Does { job: None, say: Some(Say::new("billing_stopped", &club.name, run.period_start, Some(run.id), STOPPED)) });
    }
    // Where nobody is billed there is nothing to approve.
    if run.needs_approval && !run.approved && !nothing {
        if run.reminded_at.is_some() {
            return Ok(Does::default());
        }
        let version: i32 = sqlx::query_scalar("UPDATE billing.run SET reminded_at = now(), version = version + 1 WHERE id = $1 RETURNING version")
            .bind(run.id)
            .fetch_one(&mut *tx)
            .await?;
        event(tx, &harbor(), "billing_run.waits", ("billing_run", run.id), version, json!({})).await?;
        return Ok(Does { job: None, say: Some(Say::new("billing_waits", &club.name, run.period_start, Some(run.id), APPROVE)) });
    }
    if let Some(mark) = on_record::unknown(app, tx, club.id).await? {
        nothing_more(tx, club.id, mark).await?;
        return Ok(Does { job: None, say: Some(Say::new("billing_stopped", &club.name, plan.month, None, PUT_BACK)) });
    }
    // The billing day was moved forward after they were told.
    if let Some(day) = crate::messages::remind::told(tx, run.id, club.today).await? {
        let words = format!("Members were told their money is taken on {}. Harbor starts the run on that day.", crate::documents::long(day));
        let sql = "UPDATE billing.run SET stopped = $2, version = version + 1 WHERE id = $1 AND stopped IS DISTINCT FROM $2";
        sqlx::query(sql).bind(run.id).bind(words).execute(&mut *tx).await?;
        return Ok(Does::default());
    }
    set_aside(tx, run.id).await?;
    if nothing {
        sqlx::query("UPDATE billing.run SET needs_approval = needs_approval AND approved_by IS NOT NULL, first_only = $2 WHERE id = $1")
            .bind(run.id)
            .bind(first)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE billing.run_item SET first = $2 WHERE run_id = $1").bind(run.id).bind(first).execute(&mut *tx).await?;
    }
    let mut actor = harbor();
    actor["decided_by"] = plan.decided_by.clone();
    actor["decided_at"] = json!(plan.decided_at);
    runs::goes_to(tx, run.id, "running", "billing_run.started", &actor, None).await?;
    let mut say = None;
    if run.rest_of.is_none() {
        sqlx::query("UPDATE billing.by_itself SET month = $2, once_at = NULL, updated_at = now() WHERE club_id = $1")
            .bind(club.id)
            .bind(run.period_start + Months::new(1))
            .execute(&mut *tx)
            .await?;
        // Before the first run after a move there is no month of Harbor's to compare with.
        if far < 0 && !first {
            let words = format!("It came to {} less than last month, {} percent{}.{}", sums.amount(-sums.counted), -far, sums.aside(), sums.reasons());
            let version: i32 = sqlx::query_scalar("UPDATE billing.run SET far_below = $2, version = version + 1 WHERE id = $1 RETURNING version")
                .bind(run.id)
                .bind(words)
                .fetch_one(&mut *tx)
                .await?;
            event(tx, &harbor(), "billing_run.far_below", ("billing_run", run.id), version, json!({})).await?;
            say = Some(Say::new("billing_below", &club.name, run.period_start, Some(run.id), BELOW));
        }
    }
    Ok(Does { job: Some(Job::Bill(run.id)), say })
}

/// Nobody has answered for what is far above the usual, for days that files call paid or for a month another system billed in part, so
/// those wait, and the others are billed. Neither a start nor an
/// approval by a person is an answer. True when somebody waits and nobody is left to bill.
pub(super) async fn set_aside(tx: &mut PgConnection, run: Uuid) -> Result<bool> {
    let sql = format!(
        "UPDATE billing.run_item SET state = 'held', note = CASE WHEN odd && {SLIPS} AND confirmed_at IS NULL THEN $2 WHEN account_id IN {ASKED} THEN $4
           WHEN group_no IN (SELECT group_no FROM billing.run_item WHERE run_id = $1 AND odd && {SLIPS} AND confirmed_at IS NULL) THEN $3 ELSE $5 END, credit_used_minor = 0, updated_at = now() WHERE run_id = $1 AND state = 'new' AND {ASIDE}"
    );
    let wait =
        sqlx::query(crate::db::fixed(sql)).bind(run).bind(NOTE).bind(SHARES).bind(SAID_PAID).bind(said_paid::SHARES).execute(&mut *tx).await?.rows_affected();
    let in_part = sqlx::query(crate::db::fixed(format!(
        "UPDATE billing.run_item i SET state = 'held', note = $2, updated_at = now() WHERE i.run_id = $1 AND i.state = 'new' AND {ONLY_IN_PART}"
    )))
    .bind(run)
    .bind(in_part::WAITS)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // No payer stands for these days in the run, so they are on the list of months not billed by themselves.
    let asked: Vec<(Uuid, NaiveDate, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT r.club_id, r.period_start, m.id FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id CROSS JOIN LATERAL unnest(i.in_part) m (id) WHERE r.id = $1 ORDER BY m.id",
    )
    .bind(run)
    .fetch_all(&mut *tx)
    .await?;
    for (owed, (club, _, _)) in owed::each(tx, &asked).await?.iter().zip(&asked) {
        for o in owed {
            owed::keep(tx, o, *club).await?;
        }
    }
    let nobody: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = $1 AND state = 'new' AND total_minor > 0)")
        .bind(run)
        .fetch_one(tx)
        .await?;
    Ok(wait + in_part > 0 && nobody)
}

const STOOD_STILL: &str = "The database was put back to an earlier state, and Harbor has billed since. Whoever paid since then would be charged again. Compare the payments with your payment provider, and then let it go on.";

/// Nothing more starts by itself here until a person says so.
async fn nothing_more(tx: &mut PgConnection, club: Uuid, mark: Uuid) -> Result<bool> {
    let first = on_record::told(tx, club, mark).await?;
    let version: Option<i32> = sqlx::query_scalar(
        "UPDATE billing.by_itself SET paused_by = $2, paused_at = now(), paused_why = $3, version = version + 1, updated_at = now() WHERE club_id = $1 AND bills AND paused_at IS NULL RETURNING version",
    )
    .bind(club)
    .bind(harbor())
    .bind(STOOD_STILL)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(version) = version {
        audit(tx, &harbor(), "billing_by_itself.paused", ("club", club), None, None, Some(json!({ "why": STOOD_STILL }))).await?;
        event(tx, &harbor(), "billing_by_itself.paused", ("club", club), version, json!({})).await?;
    }
    Ok(first)
}

/// What the runs held back is not charged either, and somebody is told once.
pub(super) async fn nobody_charged(app: &App, club: &Club, month: NaiveDate, mark: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let first = nothing_more(&mut tx, club.id, mark).await?;
    tx.commit().await?;
    if first {
        let bills: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.by_itself WHERE club_id = $1 AND bills)").bind(club.id).fetch_one(&app.pool).await?;
        Say::new("billing_stopped", &club.name, month, None, if bills { PUT_BACK } else { HELD_BACK }).out(app);
    }
    Ok(())
}

/// Pauses a run whose database was put back to an earlier state, whoever started it.
pub(super) async fn stand_still(app: &App, club: Uuid, run: Uuid, mark: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let paused: Option<(i32, NaiveDate, String)> = sqlx::query_as(
        "UPDATE billing.run r SET state = 'paused', failure = $2, told_at = now(), updated_at = now(), version = r.version + 1 FROM platform.club c
         WHERE r.id = $1 AND r.state = 'running' AND c.id = r.club_id RETURNING r.version, r.period_start, c.name",
    )
    .bind(run)
    .bind(STOOD_STILL)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((version, month, name)) = paused else { return Ok(()) };
    nothing_more(&mut tx, club, mark).await?;
    event(&mut tx, &harbor(), "billing_run.trouble", ("billing_run", run), version, json!({})).await?;
    tx.commit().await?;
    app.publish().await;
    Say::new("billing_stopped", &name, month, Some(run), STOOD_STILL_ALARM).out(app);
    Ok(())
}

/// What a run comes to beside last month.
#[derive(Default)]
struct Sums {
    currency: String,
    payers: i64,
    /// Payers whose bill is not last month's and all its reasons.
    unexplained: i64,
    last: i64,
    /// Payers with a bill last month.
    last_payers: i64,
    /// The difference that counts towards the limit.
    counted: i64,
    yearly: bool,
    /// The club is in its first months.
    new: bool,
    /// And it has new members.
    growing: bool,
    /// Amount and tax of the bills of last month, and of this run.
    taxed: [(i64, i64); 2],
    /// What each kind of reason comes to.
    by_reason: Vec<(String, i64)>,
}

/// The payers of run $1 whose amount is far above the usual, or who paid already as files say, with everybody who shares a membership with them.
const ASIDE: &str = "group_no > 0 AND group_no IN (SELECT group_no FROM billing.run_item WHERE run_id = $1 AND (odd && '{large,raised}' AND confirmed_at IS NULL OR account_id IN (SELECT h.account_id FROM billing.held_by_question h WHERE h.club_id = (SELECT club_id FROM billing.run WHERE id = $1))))";

async fn sums(db: &mut PgConnection, club: &Club, run: Uuid) -> Result<Sums> {
    // Whoever is set aside does not count.
    let mine = format!("NOT ({ASIDE}) AND NOT (cardinality(in_part) > 0 AND memberships = '{{}}' AND lines = '[]')");
    let sql = format!(
        "SELECT count(*) FILTER (WHERE i.total_minor > 0 AND i.mine), count(*) FILTER (WHERE i.previous_minor + r.why <> n.lines),
           coalesce(sum(i.previous_minor) FILTER (WHERE i.mine), 0)::bigint, count(*) FILTER (WHERE i.previous_minor > 0 AND i.mine)
         FROM (SELECT total_minor, previous_minor, changes, lines, {mine} AS mine FROM billing.run_item WHERE run_id = $1) i
         CROSS JOIN LATERAL (SELECT coalesce(sum((x ->> 'amount_minor')::bigint), 0) AS why FROM jsonb_array_elements(i.changes) x) r
         CROSS JOIN LATERAL (SELECT coalesce(sum((l ->> 'amount_minor')::bigint) FILTER (WHERE NOT coalesce((l ->> 'to_credit')::boolean, false)), 0) AS lines FROM jsonb_array_elements(i.lines) l) n"
    );
    let (payers, unexplained, last, last_payers): (i64, i64, i64, i64) = sqlx::query_as(crate::db::fixed(sql)).bind(run).fetch_one(&mut *db).await?;
    let sql = format!(
        "SELECT x ->> 'kind', sum((x ->> 'amount_minor')::bigint)::bigint FROM billing.run_item, jsonb_array_elements(changes) x WHERE run_id = $1 AND {mine} GROUP BY 1 ORDER BY 2, 1"
    );
    let by_reason: Vec<(String, i64)> = sqlx::query_as(crate::db::fixed(sql)).bind(run).fetch_all(&mut *db).await?;
    let months: i64 = sqlx::query_scalar("SELECT count(DISTINCT period_start) FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state = 'done'")
        .bind(club.id)
        .fetch_one(&mut *db)
        .await?;
    let sql = format!(
        "SELECT coalesce(sum(net_minor), 0)::bigint, coalesce(sum(tax_minor), 0)::bigint FROM billing.run_item WHERE run_id = $1 AND total_minor > 0 AND {mine}"
    );
    let is: (i64, i64) = sqlx::query_as(crate::db::fixed(sql)).bind(run).fetch_one(&mut *db).await?;
    let was: (i64, i64) = sqlx::query_as(
        "SELECT coalesce(sum(i.net_minor), 0)::bigint, coalesce(sum(i.tax_minor), 0)::bigint FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id
         WHERE r.club_id = $2 AND r.kind = 'bill' AND i.invoice_id IS NOT NULL AND r.period_start = (SELECT period_start - interval '1 month' FROM billing.run WHERE id = $1)",
    )
    .bind(run)
    .bind(club.id)
    .fetch_one(&mut *db)
    .await?;
    let new = months < FIRST_MONTHS;
    let of = |kind: &str| by_reason.iter().filter(|r| r.0 == kind).map(|r| r.1).sum::<i64>();
    // Yearly payments fall together in one month and are gone in the next.
    let (yearly, started) = (of("yearly"), if new { of("started") } else { 0 });
    let counted = by_reason.iter().map(|r| r.1).sum::<i64>() - yearly - started;
    Ok(Sums {
        currency: club.currency.clone(),
        payers,
        unexplained,
        last,
        last_payers,
        counted,
        yearly: yearly != 0,
        new,
        growing: started != 0,
        taxed: [was, is],
        by_reason,
    })
}

impl Sums {
    /// By how many percent the run is above last month, or below it with a sign, when that is more than the limit. Otherwise 0.
    fn far(&self, limit: i32) -> i64 {
        // In whole numbers: more than the limit, and more than some usual bills together.
        let (by, last) = (i128::from(self.counted.abs()), i128::from(self.last.max(0)));
        if last == 0 && self.new || by * 100 <= last * i128::from(limit) || last > 0 && by * i128::from(self.last_payers) <= last * i128::from(BILLS) {
            return 0;
        }
        // Without a last month all of it is more.
        let percent = if last == 0 { 100 } else { i64::try_from(by * 100 / last).unwrap_or(i64::MAX) };
        percent.max(1) * self.counted.signum()
    }

    /// What tax adds to the bills in hundredths of a percent, last month and now, when it has grown by more than five percent of them,
    /// or is above thirty where there is no last month. The amounts without tax say nothing about it.
    fn tax_jumps(&self) -> Option<(Option<i64>, i64)> {
        let points = |(net, tax): (i64, i64)| (net > 0).then(|| i64::try_from(i128::from(tax) * 10_000 / i128::from(net)).unwrap_or(i64::MAX));
        let (was, is) = (points(self.taxed[0]), points(self.taxed[1])?);
        (is > was.map_or(3_000, |w| w + 500)).then_some((was, is))
    }

    fn amount(&self, minor: i64) -> String {
        format!("{} {}", money::format(minor, &self.currency), self.currency)
    }

    fn aside(&self) -> &'static str {
        match (self.yearly, self.growing) {
            (true, true) => ", without yearly payments and new memberships",
            (true, false) => ", without yearly payments",
            (false, true) => ", without new memberships",
            (false, false) => "",
        }
    }

    /// What made it less, the largest first.
    fn reasons(&self) -> String {
        let less = self.by_reason.iter().filter(|r| r.1 < 0 && r.0 != "yearly").take(4);
        less.map(|(kind, sum)| format!(" {}: {}.", reason(kind), self.amount(-sum))).collect()
    }
}

fn reason(kind: &str) -> &'static str {
    match kind {
        "ended" => "Memberships that ended",
        "frozen" => "Freezes",
        "free_days" => "Free days",
        "price" => "Lower prices",
        "part_month" => "Parts of a month",
        "billed" => "Billed before already",
        "shared" => "Shared differently",
        "corrected" => "Corrections of days billed before",
        "extra" => "Extras",
        "once" => "Single payments last month",
        "booking_fee" => "Fewer booking fees",
        "caught_up" => "Days caught up last month",
        _ => "Other reasons",
    }
}

fn many(n: i64, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn at(month: &str, day: i32, hour: i32, zone: Zone) -> String {
        due_at(month.parse().unwrap(), day, hour, zone).to_rfc3339()
    }

    #[test]
    fn tax_that_grows_far_more_than_the_bills_is_seen() {
        let of = |was, is| Sums { taxed: [was, is], ..Sums::default() }.tax_jumps();
        assert_eq!(of((100_000, 8_875), (200_000, 17_750)), None);
        assert_eq!(of((100_000, 8_875), (100_000, 88_750)), Some((Some(887), 8_875)));
        assert_eq!(of((100_000, 0), (100_000, 20_000)), Some((Some(0), 2_000)), "a tax that was never charged before");
        assert_eq!((of((0, 0), (100_000, 27_000)), of((0, 0), (100_000, 31_000))), (None, Some((None, 3_100))));
        assert_eq!(of((100_000, 20_000), (0, 0)), None);
    }

    #[test]
    fn a_club_is_billed_at_its_own_hour() {
        assert_eq!(at("2030-01-01", 1, 6, Zone::of_club("America/New_York")), "2030-01-01T11:00:00+00:00");
        assert_eq!(at("2030-07-01", 1, 6, Zone::of_club("America/New_York")), "2030-07-01T10:00:00+00:00");
        assert_eq!(at("2030-01-01", 28, 0, Zone::of_club("Asia/Tokyo")), "2030-01-27T15:00:00+00:00");
    }

    #[test]
    fn on_the_day_the_clocks_change_there_is_one_hour_and_no_other() {
        // 2:00 to 3:00 is left out on March 10, 2030, and 1:00 to 2:00 comes twice on November 3.
        let zone = Zone::of_club("America/New_York");
        assert_eq!(at("2030-03-01", 10, 2, zone), at("2030-03-01", 10, 3, zone));
        assert_eq!(at("2030-03-01", 10, 3, zone), "2030-03-10T07:00:00+00:00");
        assert_eq!(at("2030-11-01", 3, 1, zone), "2030-11-03T05:00:00+00:00");
    }

    fn sums(last: i64, last_payers: i64, counted: i64) -> Sums {
        Sums { currency: "USD".into(), payers: 1, last, last_payers, counted, ..Sums::default() }
    }

    #[test]
    fn the_limit_counts_once_the_difference_is_more_than_a_few_bills() {
        // A thousand members at 100.00.
        assert_eq!(sums(10_000_000, 1000, 2_500_000).far(25), 0);
        assert_eq!(sums(10_000_000, 1000, 2_600_000).far(25), 26);
        assert_eq!(sums(10_000_000, 1000, -4_000_000).far(25), -40);
        // Twelve members. Five more are no slip, and a price with two zeros too many is one.
        assert_eq!(sums(120_000, 12, 50_000).far(25), 0);
        assert_eq!(sums(120_000, 12, 990_000).far(25), 825);
        // Nothing last month.
        assert_eq!(sums(0, 0, 0).far(25), 0);
        assert_eq!(sums(0, 0, 5_000).far(25), 100);
        assert_eq!(Sums { new: true, ..sums(0, 0, 5_000) }.far(25), 0);
    }
}
