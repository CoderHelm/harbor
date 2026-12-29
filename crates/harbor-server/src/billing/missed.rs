//! Months nobody was billed for. They wait until a person bills them or decides not to, also when later months were billed since.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{Months, NaiveDate};
use harbor_core::money;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::fees::hold_people;
use super::invoices::{self, Invoice, Line, New, hold, limit, reason};
use super::ledger::PAYER;
use super::owed::{self, For, Owed, month_of};
use super::payments::{NOT_OURS, PAID_THERE, PART_NOT_OURS, may_charge, paid_there};
use super::runs::{Ways, books, dues, payers};
use super::settings::{self, Club};
use super::slips::{self, RaisedPrice};
use super::{stops, tries};
use crate::app::App;
use crate::auth::Caller;
use crate::bulk::actions::{Choice, Looked, Part, Seen};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::{fixed, lock_key, one_moment};
use crate::error::{Error, Problem, Result, Sent};

/// So many are shown. How many there are is told as well.
const SHOWN: usize = 500;
/// So many of one month.
const OF_A_MONTH: usize = 5_000;

/// Looks for what no run bills any more: months that passed without one, of memberships that have ended since. Nobody is billed for
/// them by itself. They are listed until a person decides. It keeps no mark, since a day in the past can be typed as the last one later on.
pub async fn look(app: &App, club: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let this = month_of(crate::db::today(&mut *tx, Some(club)).await?).0;
    // A run takes in the month before its own. A club that starts its runs by hand has missed a month when it billed one before and one after.
    let months: Vec<NaiveDate> = sqlx::query_scalar(
        "WITH run AS (SELECT period_start AS month FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND rest_of IS NULL AND started_at IS NOT NULL AND state IN ('running', 'paused', 'done'))
         SELECT DISTINCT g::date FROM (SELECT from_month AS first, least((until_month - interval '1 month')::date, $2) AS last FROM billing.by_itself_time WHERE club_id = $1
             UNION ALL SELECT min(month), least(max(month), $2) FROM run HAVING count(*) > 0) x
           LEFT JOIN platform.run_by b ON b.club_id = $1 AND b.area = 'payments' AND b.activity_id IS NULL
           CROSS JOIN LATERAL generate_series(greatest(x.first, date_trunc('month', b.charge_day)::date)::timestamp, x.last::timestamp, interval '1 month') g
         WHERE NOT EXISTS (SELECT 1 FROM run WHERE month IN (g::date, (g + interval '1 month')::date)) ORDER BY 1",
    )
    .bind(club)
    .bind(this - Months::new(2))
    .fetch_all(&mut *tx)
    .await?;
    owed::passed_by(&mut tx, club, &months, this - Months::new(1)).await?;
    Ok(tx.commit().await?)
}

/// What a membership owes for one month and nobody was billed for.
struct Month {
    club_id: Uuid,
    membership_id: Uuid,
    month: NaiveDate,
    /// The run that left it out, while a run can still bill it.
    run_id: Option<Uuid>,
    /// Each with the row it waits in, once later days are billed.
    owed: Vec<(Option<Uuid>, Owed)>,
}

impl Month {
    fn amount(&self) -> i64 {
        self.owed.iter().map(|o| o.1.amount()).sum()
    }
}

/// The oldest month first.
async fn find(db: &mut PgConnection, clubs: Option<&[Uuid]>, only: Option<Uuid>) -> Result<Vec<Month>> {
    let mut asked: Vec<(Uuid, NaiveDate, Uuid)> = Vec::new();
    let mut runs: Vec<Uuid> = Vec::new();
    let mut seen = HashSet::new();
    // The newest run that left a membership out is asked about, as in the number beside it.
    for h in tries::held(db, clubs, only).await? {
        for m in h.memberships.iter().filter(|m| only.is_none_or(|o| o == **m)) {
            if seen.insert((h.club_id, *m)) {
                asked.push((h.club_id, h.month, *m));
                runs.push(h.run_id);
            }
        }
    }
    let mut out: BTreeMap<(NaiveDate, Uuid, Uuid), Month> = BTreeMap::new();
    let mut add = |club_id: Uuid, run_id: Option<Uuid>, row: Option<Uuid>, o: Owed| {
        let (month, membership_id) = (month_of(o.from).0, o.membership_id);
        let new = || Month { club_id, membership_id, month, run_id, owed: Vec::new() };
        out.entry((month, club_id, membership_id)).or_insert_with(new).owed.push((row, o));
    };
    for ((a, run), found) in asked.iter().zip(runs).zip(owed::each(db, &asked).await?) {
        for o in found.into_iter().filter(|o| o.amount() != 0) {
            add(a.0, Some(run), None, o);
        }
    }
    for (row, found) in owed::kept(db, clubs, only).await? {
        for o in found {
            add(row.club_id, None, Some(row.id), o);
        }
    }
    Ok(out.into_values().collect())
}

/// A month of a membership that nobody was billed for.
#[derive(Serialize, ToSchema)]
pub struct UnbilledMonth {
    pub membership_id: Uuid,
    /// The first day of the month.
    pub month: NaiveDate,
    pub club_id: Uuid,
    pub account_id: Uuid,
    /// Whoever pays for the membership.
    pub payer: Option<String>,
    pub person_id: Option<Uuid>,
    /// Whoever holds it.
    pub person: Option<String>,
    pub plan: String,
    /// The last day of the membership, when it is over.
    pub ended_on: Option<NaiveDate>,
    /// The days nobody was billed for. A year is owed whole from its first day.
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// What the days cost by what is known now, whoever pays it and without tax that is added.
    pub amount_minor: i64,
    pub currency: String,
    /// The run that left it out. Empty when later months were billed since, so that no run bills this one any more.
    pub run_id: Option<Uuid>,
    /// Why it cannot be billed right now. Empty when it can.
    pub cannot_bill: Option<String>,
    /// The prices in it that are far above what they were, while nobody has said that they are right. Billing the month by hand answers
    /// for this one bill only.
    pub raised: Vec<RaisedPrice>,
    /// The whole bill of the payer was far above what others pay, and nobody has said that it is right.
    pub large: bool,
}

#[derive(Serialize, ToSchema)]
pub struct UnbilledMonths {
    /// How many there are. The oldest 500 are shown, or 5,000 of the month that was asked for.
    pub count: i64,
    pub months: Vec<UnbilledMonth>,
    /// What each month comes to, also what is not shown.
    pub in_months: Vec<UnbilledIn>,
}

/// All of one month that nobody was billed for.
#[derive(Serialize, ToSchema)]
pub struct UnbilledIn {
    /// The first day of the month.
    pub month: NaiveDate,
    pub count: i64,
    pub amount_minor: i64,
    /// How many of these memberships are over.
    pub ended: i64,
    pub ended_minor: i64,
}

#[derive(Deserialize, IntoParams)]
pub struct UnbilledFind {
    pub club_id: Uuid,
    /// Only this month, by any of its days.
    pub month: Option<NaiveDate>,
}

/// The months nobody was billed for at a club, the oldest first. Each stays here until it is billed, costs nothing any more, or a
/// person decides not to bill it. Days that another system billed are never here.
#[utoipa::path(get, path = "/v1/billing/unbilled", operation_id = "listUnbilledMonths", tag = "Billing", params(UnbilledFind),
    responses((status = 200, body = UnbilledMonths), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<UnbilledFind>) -> Result<Json<UnbilledMonths>> {
    caller.need_at("billing.read", q.club_id)?;
    let mut db = one_moment(&app.pool).await?;
    let club = settings::as_it_is(&mut db, q.club_id).await?;
    let all = Box::pin(find(&mut db, Some(&[club.id]), None)).await?;
    let ended: HashMap<Uuid, NaiveDate> =
        sqlx::query_as("SELECT id, ends_on FROM memberships.membership WHERE id = ANY($1) AND ends_on < $2 AND state <> 'cancelled'")
            .bind(all.iter().map(|m| m.membership_id).collect::<Vec<_>>())
            .bind(club.today)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
    let mut in_months: Vec<UnbilledIn> = Vec::new();
    for m in &all {
        if in_months.last().is_none_or(|i| i.month != m.month) {
            in_months.push(UnbilledIn { month: m.month, count: 0, amount_minor: 0, ended: 0, ended_minor: 0 });
        }
        let (Some(i), amount) = (in_months.last_mut(), m.amount()) else { continue };
        i.count += 1;
        i.amount_minor += amount;
        if ended.contains_key(&m.membership_id) {
            i.ended += 1;
            i.ended_minor += amount;
        }
    }
    let only = q.month.map(|m| month_of(m).0);
    let all: Vec<Month> = all.into_iter().filter(|m| only.is_none_or(|o| o == m.month)).collect();
    let count = all.len() as i64;
    let all: Vec<Month> = all.into_iter().take(if only.is_some() { OF_A_MONTH } else { SHOWN }).collect();
    #[derive(FromRow)]
    struct Payer {
        id: Uuid,
        name: Option<String>,
        ours: bool,
        paid_there: bool,
    }
    let sql = format!(
        "SELECT a.id, {PAYER} AS name, platform.may_charge(a.club_id, a.person_id) AS ours, billing.paid_there(a.id) AS paid_there FROM billing.account a WHERE a.id = ANY($1)"
    );
    let ids: Vec<Uuid> = all.iter().flat_map(|m| m.owed.first()).map(|o| o.1.account_id).collect();
    let rows: Vec<Payer> = sqlx::query_as(fixed(sql)).bind(ids).fetch_all(&mut *db).await?;
    let payers: HashMap<Uuid, Payer> = rows.into_iter().map(|p| (p.id, p)).collect();
    let asked: Vec<(Uuid, NaiveDate)> = all.iter().map(|m| (m.membership_id, m.month)).collect();
    let mut waits = slips::waits(&mut db, club.id, &asked).await?;
    let mut months = Vec::with_capacity(all.len());
    for m in all {
        let (raised, large) = waits.remove(&(m.membership_id, m.month)).unwrap_or_default();
        let amount_minor = m.amount();
        let (from, to) = (m.owed.iter().map(|o| o.1.from).min().unwrap_or(m.month), m.owed.iter().map(|o| o.1.to).max().unwrap_or(m.month));
        let Some((_, first)) = m.owed.into_iter().next() else { continue };
        let payer = payers.get(&first.account_id);
        months.push(UnbilledMonth {
            membership_id: m.membership_id,
            month: m.month,
            club_id: m.club_id,
            account_id: first.account_id,
            payer: payer.and_then(|p| p.name.clone()),
            person_id: first.person_id,
            person: first.person,
            plan: first.plan,
            ended_on: ended.get(&m.membership_id).copied(),
            from,
            to,
            amount_minor,
            currency: club.currency.clone(),
            run_id: m.run_id,
            cannot_bill: payer.and_then(|p| if !p.ours { Some(NOT_OURS) } else { p.paid_there.then_some(PAID_THERE) }).map(Into::into),
            raised,
            large,
        });
    }
    Ok(Json(UnbilledMonths { count, months, in_months }))
}

/// Looks up the month again and holds everybody it is about: the payers, the people, the membership.
async fn held(tx: &mut PgConnection, caller: &Caller, membership: Uuid, month: NaiveDate) -> Result<(Club, Month, HashMap<Uuid, invoices::Payer>)> {
    let nothing = || Error::conflict("Nothing is left to decide for this month. It was billed since, or it costs nothing any more.");
    let may = |club| caller.need_of("billing.read", club, "membership").and_then(|()| caller.need_of("billing.write", club, "membership"));
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM memberships.membership WHERE id = $1").bind(membership).fetch_optional(&mut *tx).await?;
    let own = club.ok_or_else(|| Error::not_found("membership"))?;
    let month = month_of(month).0;
    let one =
        async |tx: &mut PgConnection| -> Result<Option<Month>> { Ok(Box::pin(find(tx, None, Some(membership))).await?.into_iter().find(|m| m.month == month)) };
    let Some(before) = one(tx).await? else {
        may(own)?;
        return Err(nothing());
    };
    may(before.club_id)?;
    let club = settings::to_bill(tx, before.club_id).await?;
    let mut who = who(tx, &club, &before).await?;
    who.sort_unstable();
    who.dedup();
    let mut held = HashMap::new();
    for account in &who {
        held.insert(*account, hold(tx, *account).await?);
    }
    hold_people(tx, &[membership], &[]).await?;
    sqlx::query("SELECT id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(membership).execute(&mut *tx).await?;
    // From here on nobody takes over or goes back until this is saved, so the answer stays true.
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    let now = one(tx).await?.ok_or_else(nothing)?;
    if now.club_id != club.id || self::who(tx, &club, &now).await?.iter().any(|a| !held.contains_key(a)) {
        return Err(Error::conflict("Somebody else is changing this right now. Try again."));
    }
    Ok((club, now, held))
}

/// Everybody who pays a part of it.
async fn who(tx: &mut PgConnection, club: &Club, m: &Month) -> Result<Vec<Uuid>> {
    let owed: Vec<Owed> = m.owed.iter().map(|o| o.1.clone()).collect();
    let mut out: Vec<Uuid> =
        dues(&owed, &payers(tx, club, &owed).await?, &books(tx, club.id).await?, &Ways::default(), club).into_keys().map(|k| k.0).collect();
    out.extend(owed.iter().map(|o| o.account_id));
    Ok(out)
}

fn same(club: &Club, m: &Month, told: i64) -> Result<()> {
    let now = m.amount();
    if now == told {
        return Ok(());
    }
    let amount = |minor| money::format(minor, &club.currency);
    Err(Error::conflict(format!("This month comes to {} {} now and not {}. Look at it again.", amount(now), club.currency, amount(told))))
}

/// Writes down what became of the days. The database keeps each day once, and no run bills one that is settled here.
async fn settle(tx: &mut PgConnection, m: &Month, how: &str, why: Option<&str>, actor: &Value) -> Result<()> {
    let mut rows = HashSet::new();
    for (row, o) in &m.owed {
        let done = match (row, o.what) {
            (Some(id), _) if !rows.insert(*id) => continue,
            (Some(id), _) => {
                sqlx::query("UPDATE billing.missed_days SET settled_at = now(), settled_by = $2, how = $3, reason = $4 WHERE id = $1 AND settled_at IS NULL")
                    .bind(id)
                    .bind(actor)
                    .bind(how)
                    .bind(why)
                    .execute(&mut *tx)
                    .await?
            }
            // The line of something owed once has a key of its own.
            (None, For::Once(_)) if how == "billed" => continue,
            (None, what) => {
                let (addon, change) = match what {
                    For::Plan => (None, None),
                    For::Extra(id) => (Some(id), None),
                    For::Once(id) => (None, Some(id)),
                };
                sqlx::query(
                    "INSERT INTO billing.missed_days (id, membership_id, addon_id, change_id, club_id, first_day, last_day, settled_at, settled_by, how, reason)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, now(), $8, $9, $10) ON CONFLICT DO NOTHING",
                )
                .bind(o.id)
                .bind(o.membership_id)
                .bind(addon)
                .bind(change)
                .bind(m.club_id)
                .bind(o.from)
                .bind(o.to)
                .bind(actor)
                .bind(how)
                .bind(why)
                .execute(&mut *tx)
                .await?
            }
        };
        if done.rows_affected() != 1 {
            return Err(Error::conflict("Somebody has decided about this month already."));
        }
        stops::here().await;
    }
    // The newest run counted it among what somebody has to look at.
    sqlx::query(
        "UPDATE billing.run r SET left_over = r.left_over - 1, version = r.version + 1, updated_at = now(), left_who = CASE
             WHEN EXISTS (SELECT 1 FROM memberships.membership o WHERE o.account_id = m.account_id AND o.id <> m.id AND o.id = ANY(r.left_who)) THEN array_remove(r.left_who, m.id)
             ELSE array_remove(array_remove(r.left_who, m.id), m.account_id) END
         FROM memberships.membership m
         WHERE m.id = $2 AND r.period_start = $3 AND r.state = 'done' AND r.left_over > 0 AND m.id = ANY(r.left_who)
           AND r.id = (SELECT id FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state <> 'dropped' ORDER BY created_at DESC, id DESC LIMIT 1)",
    )
    .bind(m.club_id)
    .bind(m.membership_id)
    .bind(m.month)
    .execute(&mut *tx)
    .await?;
    // A run that set them aside has nothing left to ask or to bill, once all their memberships are settled.
    sqlx::query("SELECT id FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state = 'done' AND period_start = $2 ORDER BY id FOR UPDATE")
        .bind(m.club_id)
        .bind(m.month)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE billing.run_item i SET state = 'gone', note = $4, updated_at = now() FROM billing.run r
         WHERE r.id = i.run_id AND r.club_id = $1 AND r.kind = 'bill' AND r.state = 'done' AND r.period_start = $3 AND i.state = 'held' AND $2 = ANY(i.memberships)
           AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements(i.lines) l WHERE l ->> 'booking_id' IS NOT NULL)
           AND NOT EXISTS (SELECT 1 FROM unnest(i.memberships) m(id) WHERE NOT EXISTS (SELECT 1 FROM billing.missed_days d
             WHERE d.membership_id = m.id AND d.addon_id IS NULL AND d.change_id IS NULL AND d.settled_at IS NOT NULL AND daterange(d.first_day, d.last_day, '[]') && daterange(r.period_start, r.period_end, '[]')))",
    )
    .bind(m.club_id)
    .bind(m.membership_id)
    .bind(m.month)
    .bind(if how == "billed" { "Somebody billed this month by hand." } else { "Somebody decided not to bill this month." })
    .execute(tx)
    .await?;
    Ok(())
}

/// The line as it is on a bill by hand. It names its days itself and has a key that the database takes once.
fn by_hand(mut line: Line, rows: &HashMap<Uuid, Uuid>, n: usize) -> Line {
    if let (Some((from, to)), Some(days)) = (line.period.take(), line.days.take()) {
        let days_of = format!("{} to {}", from.format("%b %-d, %Y"), to.format("%b %-d, %Y"));
        line.detail = Some(line.detail.map_or(days_of.clone(), |d| format!("{days_of}, {d}")));
        line.once_key = Some(format!("missed:{}:{n}", rows.get(&days).unwrap_or(&days)));
    }
    line
}

/// Bills one month. Another amount than `told` is refused. Gives back the invoices and the version of the membership.
async fn bill_one(tx: &mut PgConnection, caller: &Caller, id: Uuid, month: NaiveDate, told: i64, part: Option<Part>) -> Result<(Vec<Uuid>, i32)> {
    let (club, m, held) = Box::pin(self::held(tx, caller, id, month)).await?;
    same(&club, &m, told)?;
    let actor = caller.actor();
    let owed: Vec<Owed> = m.owed.iter().map(|o| o.1.clone()).collect();
    let rows: HashMap<Uuid, Uuid> = m.owed.iter().filter_map(|(row, o)| Some((o.id, (*row)?))).collect();
    let own = owed.first().map(|o| (o.account_id, o.person_id));
    let due = dues(&owed, &payers(tx, &club, &owed).await?, &books(tx, club.id).await?, &Ways::default(), &club);
    let rates = settings::rates(tx, club.id, m.month).await?;
    settle(tx, &m, "billed", None, &actor).await?;
    let (mut made, mut n) = (Vec::new(), 0);
    for ((account, _), d) in due {
        let bill = d.bill(&rates, &club);
        if bill.priced.total() == 0 {
            continue;
        }
        let whole = own.is_some_and(|o| o.0 == account);
        if !may_charge(tx, account).await? {
            return Err(Error::conflict(if whole { NOT_OURS } else { PART_NOT_OURS }));
        }
        if paid_there(tx, account).await? {
            return Err(Error::conflict(PAID_THERE));
        }
        let period = bill.lines.iter().filter_map(|l| l.period).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        let mut lines = Vec::with_capacity(bill.lines.len());
        for line in bill.lines {
            lines.push(by_hand(line, &rows, n));
            n += 1;
        }
        let payer = held.get(&account).ok_or_else(|| Error::not_found("account"))?;
        made.push(Box::pin(invoices::issue(tx, &club, payer, New { lines, due_on: None, period, run_id: None, taxed_on: m.month, actor: &actor })).await?.id);
    }
    if made.is_empty() {
        return Err(Error::conflict("This month comes to nothing, so there is nothing to bill."));
    }
    let about = json!({ "club_id": club.id, "month": m.month, "amount_minor": told, "currency": club.currency, "invoices": made });
    let about = with_part(about, part);
    audit(tx, &actor, "membership.month_billed", ("membership", id), own.and_then(|o| o.1), None, Some(about)).await?;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    event(tx, &actor, "membership.month_billed", ("membership", id), version, json!({ "club_id": club.id, "month": m.month, "invoice_ids": made })).await?;
    Ok((made, version))
}

/// Decides that one month is not billed. Gives back its first day and the version of the membership.
async fn let_one_go(
    tx: &mut PgConnection,
    caller: &Caller,
    id: Uuid,
    month: NaiveDate,
    (told, why): (i64, &str),
    part: Option<Part>,
) -> Result<(NaiveDate, i32)> {
    one_at_a_time(tx, caller).await?;
    let (club, m, _) = Box::pin(held(tx, caller, id, month)).await?;
    same(&club, &m, told)?;
    limit(caller, &club, told + gone_today(tx, caller, club.id).await?)?;
    let actor = caller.actor();
    settle(tx, &m, "let_go", Some(why), &actor).await?;
    let person = m.owed.first().and_then(|o| o.1.person_id);
    let about = json!({ "club_id": club.id, "month": m.month, "amount_minor": told, "currency": club.currency, "reason": why });
    let about = with_part(about, part);
    audit(tx, &actor, "membership.month_not_billed", ("membership", id), person, None, Some(about)).await?;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    event(tx, &actor, "membership.month_not_billed", ("membership", id), version, json!({ "club_id": club.id, "month": m.month })).await?;
    Ok((m.month, version))
}

/// Two decisions of one person in the same moment would not see each other's amount. This comes before anybody else is held.
async fn one_at_a_time(tx: &mut PgConnection, caller: &Caller) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key(&format!("let go {}", caller.person()?))).execute(tx).await?;
    Ok(())
}

/// What this person has let go at the club today. The limit is for all of it, or a large amount would go in small pieces.
async fn gone_today(tx: &mut PgConnection, caller: &Caller, club: Uuid) -> Result<i64> {
    let actor = caller.actor();
    let who = actor["id"].as_str().unwrap_or_default();
    Ok(sqlx::query_scalar(
        "SELECT coalesce(sum((l.after ->> 'amount_minor')::bigint), 0)::bigint FROM platform.audit_log l JOIN platform.club c ON c.id = $1
         WHERE l.occurred_at >= platform.moment(platform.today(c.id)::timestamp, c.zone_moments, c.zone_offsets)
           AND l.action = 'membership.month_not_billed' AND l.actor ->> 'id' = $2 AND l.after ->> 'club_id' = c.id::text",
    )
    .bind(club)
    .bind(who)
    .fetch_one(tx)
    .await?)
}

fn with_part(mut about: Value, part: Option<Part>) -> Value {
    if let Some(part) = part {
        (about["part_of"], about["count"]) = (json!(part.of), json!(part.count));
    }
    about
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct BillMonth {
    /// What `listUnbilledMonths` said it comes to. Another amount is refused, so nobody is billed something else than was seen.
    pub amount_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct BilledMonth {
    /// One for each payer.
    pub invoices: Vec<Invoice>,
}

/// Bill a month that nobody was billed for, once. It makes an invoice for each payer and charges nobody. Only a person can.
#[utoipa::path(post, path = "/v1/billing/unbilled/{membership_id}/{month}/bill", operation_id = "billUnbilledMonth", tag = "Billing",
    params(("membership_id" = Uuid, Path), ("month" = NaiveDate, Path, description = "A day of the month")), request_body = BillMonth,
    responses((status = 201, body = BilledMonth), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn bill(
    State(app): State<App>,
    caller: Caller,
    Path((id, month)): Path<(Uuid, NaiveDate)>,
    headers: HeaderMap,
    body: Sent<BillMonth>,
) -> Result<Answer> {
    // Whoever decides has seen the list.
    caller.need_any(&["billing.read"])?;
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/unbilled/{id}/{month}/bill"));
    let tx = &mut change.tx;
    let (made, version) = Box::pin(bill_one(tx, &caller, id, month, body.amount_minor, None)).await?;
    stops::here().await;
    let mut invoices = Vec::with_capacity(made.len());
    for invoice in made {
        invoices.push(invoices::one(tx, invoice).await?);
    }
    let answer = Answer::new(StatusCode::CREATED, version, &BilledMonth { invoices })?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LetMonthGo {
    /// What `listUnbilledMonths` said it comes to. Another amount is refused.
    pub amount_minor: i64,
    /// Why nobody is billed. It is kept in Activity with your name.
    pub reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct MonthLetGo {
    pub membership_id: Uuid,
    pub month: NaiveDate,
    pub amount_minor: i64,
}

/// Decide that nobody is billed for a month. No run bills it afterwards, and it cannot be taken back. Only a person can. What
/// one person lets go at a club in a day is counted together, and more than the club's limit needs `billing.refund`.
#[utoipa::path(post, path = "/v1/billing/unbilled/{membership_id}/{month}/let-go", operation_id = "letUnbilledMonthGo", tag = "Billing",
    params(("membership_id" = Uuid, Path), ("month" = NaiveDate, Path, description = "A day of the month")), request_body = LetMonthGo,
    responses((status = 200, body = MonthLetGo), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn let_go(
    State(app): State<App>,
    caller: Caller,
    Path((id, month)): Path<(Uuid, NaiveDate)>,
    headers: HeaderMap,
    body: Sent<LetMonthGo>,
) -> Result<Answer> {
    // Whoever decides has seen the list.
    caller.need_any(&["billing.read"])?;
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/unbilled/{id}/{month}/let-go"));
    let tx = &mut change.tx;
    let (month, version) = Box::pin(let_one_go(tx, &caller, id, month, (body.amount_minor, why), None)).await?;
    stops::here().await;
    let answer = Answer::new(StatusCode::OK, version, &MonthLetGo { membership_id: id, month, amount_minor: body.amount_minor })?;
    change.finish(&app, answer).await
}

/// What is asked for many memberships at once: one month of a club, with what each of them was said to come to.
#[derive(Deserialize)]
struct Many {
    club_id: Uuid,
    month: NaiveDate,
    amounts: HashMap<Uuid, i64>,
    reason: Option<String>,
}

impl Many {
    fn read(set: &Value) -> Result<Self> {
        let mut many: Many = serde_json::from_value(set.clone())
            .map_err(|_| Error::invalid("set", "Send club_id, month, and amounts with the amount of each membership as listUnbilledMonths says it."))?;
        many.month = month_of(many.month).0;
        Ok(many)
    }

    /// What is still open of the chosen ones, for somebody who may decide about it.
    async fn open(&self, db: &mut PgConnection, caller: &Caller, chosen: &[Uuid]) -> Result<Vec<Month>> {
        for right in ["billing.read", "billing.write"] {
            caller.need_at(right, self.club_id)?;
        }
        let chosen: HashSet<&Uuid> = chosen.iter().collect();
        let all = Box::pin(find(db, Some(&[self.club_id]), None)).await?;
        Ok(all.into_iter().filter(|m| m.month == self.month && chosen.contains(&m.membership_id)).collect())
    }

    fn told(&self, m: &Month) -> bool {
        self.amounts.get(&m.membership_id) == Some(&m.amount())
    }
}

async fn look_at(db: &mut PgConnection, caller: &Caller, choice: Choice<'_>, billing: bool) -> Result<Looked> {
    let many = Many::read(choice.set)?;
    if !billing {
        reason(many.reason.as_deref().unwrap_or_default())?;
    }
    let open = many.open(db, caller, choice.chosen).await?;
    let club = settings::as_it_is(db, many.club_id).await?;
    let names: HashMap<Uuid, (Option<String>, bool, bool)> = sqlx::query_as::<_, (Uuid, Option<String>, bool, bool)>(fixed(format!(
        "SELECT a.id, {PAYER}, platform.may_charge(a.club_id, a.person_id), billing.paid_there(a.id) FROM billing.account a WHERE a.id = ANY($1)"
    )))
    .bind(open.iter().filter_map(|m| m.owed.first()).map(|o| o.1.account_id).collect::<Vec<_>>())
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .map(|(id, name, ours, there)| (id, (name, ours, there)))
    .collect();
    let asked: Vec<(Uuid, NaiveDate)> = open.iter().map(|m| (m.membership_id, m.month)).collect();
    let waits = slips::waits(db, club.id, &asked).await?;
    // Many small amounts together are one large one.
    let all: i64 = open.iter().filter(|m| many.told(m)).map(Month::amount).sum();
    let too_much = if billing { None } else { limit(caller, &club, all + gone_today(db, caller, club.id).await?).err() };
    let too_much = too_much.map(|e| if let Error::Told(p) = e { p.detail } else { "This is more than you can let go here.".into() });
    let money = |minor| format!("{} {}", money::format(minor, &club.currency), club.currency);
    let (mut rows, mut sum) = (Vec::new(), 0);
    let ids: HashSet<&Uuid> = choice.ids.iter().collect();
    for m in open.iter().filter(|m| ids.contains(&m.membership_id)) {
        let Some((_, first)) = m.owed.first() else { continue };
        let payer = names.get(&first.account_id);
        let question = waits.get(&(m.membership_id, m.month)).is_some_and(|(raised, large)| !raised.is_empty() || *large);
        let why = if !many.told(m) {
            Some(("changed", "The amount has changed".to_string()))
        } else if let Some(why) = &too_much {
            Some(("limit", why.clone()))
        } else if !billing {
            None
        } else if payer.is_none_or(|p| !p.1) {
            Some(("not_ours", NOT_OURS.into()))
        } else if payer.is_some_and(|p| p.2) {
            Some(("paid_there", PAID_THERE.into()))
        } else if question {
            Some(("price", "The price is far above usual. Open each of these and decide".into()))
        } else {
            None
        };
        if why.is_none() {
            sum += m.amount();
        }
        let name = first.person.clone().or_else(|| payer.and_then(|p| p.0.clone())).unwrap_or_else(|| "Unknown".into());
        let detail = payer.and_then(|p| p.0.clone()).filter(|p| *p != name).map_or(first.plan.clone(), |p| format!("{}, paid by {p}", first.plan));
        let cannot = why.map(|(key, why)| (key.to_string(), why));
        rows.push(Seen { id: m.membership_id, name, detail: Some(detail), was: None, value: Some(money(m.amount())), note: None, cannot });
    }
    let mut effect = vec![("Comes to", money(sum))];
    if billing {
        effect.push(("What happens", "Each payer gets an invoice. No one is charged now".into()));
    }
    Ok(Looked { rows, effect })
}

pub async fn look_to_bill(db: &mut PgConnection, caller: &Caller, choice: Choice<'_>) -> Result<Looked> {
    look_at(db, caller, choice, true).await
}

pub async fn look_to_let_go(db: &mut PgConnection, caller: &Caller, choice: Choice<'_>) -> Result<Looked> {
    look_at(db, caller, choice, false).await
}

/// Holds the payers of all of them in one order, as everything does that holds several.
async fn hold_all(tx: &mut PgConnection, caller: &Caller, many: &Many, ids: &[Uuid]) -> Result<()> {
    let club = settings::to_bill(tx, many.club_id).await?;
    let mut payers = Vec::new();
    for m in many.open(tx, caller, ids).await? {
        payers.extend(who(tx, &club, &m).await?);
    }
    payers.sort_unstable();
    payers.dedup();
    for account in payers {
        hold(tx, account).await?;
    }
    Ok(())
}

pub async fn bill_many(tx: &mut PgConnection, caller: &Caller, choice: Choice<'_>, part: Part) -> Result<()> {
    let many = Many::read(choice.set)?;
    hold_all(tx, caller, &many, choice.ids).await?;
    for id in choice.ids {
        let told = many.amounts.get(id).copied().unwrap_or_default();
        Box::pin(bill_one(tx, caller, *id, many.month, told, Some(part))).await?;
    }
    Ok(())
}

pub async fn let_many_go(tx: &mut PgConnection, caller: &Caller, choice: Choice<'_>, part: Part) -> Result<()> {
    let many = Many::read(choice.set)?;
    let why = reason(many.reason.as_deref().unwrap_or_default())?;
    one_at_a_time(tx, caller).await?;
    hold_all(tx, caller, &many, choice.ids).await?;
    for id in choice.ids {
        let told = many.amounts.get(id).copied().unwrap_or_default();
        Box::pin(let_one_go(tx, caller, *id, many.month, (told, why), Some(part))).await?;
    }
    Ok(())
}
