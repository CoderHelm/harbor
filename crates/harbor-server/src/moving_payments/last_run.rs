//! Holding Harbor against the last run of the old system, membership by membership.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{Days, Months, NaiveDate};
use harbor_core::paying::{ChargeTaken, Compared, LastRunKind, Reason, Was, Would, compare};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::billing::owed::month_of;
use crate::billing::runs::NewPayers;
use crate::billing::{accounts, runs, settings};
use crate::db::one_moment;
use crate::error::{Error, Problem, Result};

#[derive(FromRow)]
struct Row {
    source_key: Option<String>,
    membership_id: Option<Uuid>,
    account_id: Uuid,
    paid_on: NaiveDate,
    period_from: Option<NaiveDate>,
    method_id: Option<Uuid>,
    result: String,
    amount_minor: i64,
}

pub struct LastRun {
    pub month: NaiveDate,
    pub compared: Vec<Compared<Uuid>>,
    /// The old system's own numbers of the payments, by the line used in `compared`.
    keys: Vec<Option<String>>,
}

#[derive(FromRow)]
struct PaidBefore {
    membership_id: Uuid,
    cause: String,
    period_from: Option<NaiveDate>,
    period_to: Option<NaiveDate>,
    amount_minor: i64,
}

#[derive(FromRow)]
struct Known {
    id: Uuid,
    ends_on: Option<NaiveDate>,
}

/// The month the old system last ran for. None when no run of it was brought over.
pub async fn month(db: &mut PgConnection, club: Uuid) -> Result<Option<NaiveDate>> {
    let day: Option<NaiveDate> = sqlx::query_scalar(
        "SELECT max(coalesce(p.period_from, p.paid_on)) FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1 AND p.cause = 'recurring'",
    )
    .bind(club)
    .fetch_one(db)
    .await?;
    Ok(day.map(|d| month_of(d).0))
}

/// Compares the old system's last run with what Harbor would have charged for the same month,
/// or with a run that Harbor has worked out and not started.
pub async fn hold(db: &mut PgConnection, club: Uuid, run: Option<Uuid>) -> Result<Option<LastRun>> {
    let Some(first) = month(db, club).await? else { return Ok(None) };
    let last = month_of(first).1;
    let club = settings::as_it_is(db, club).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.source_key, p.membership_id, p.account_id, p.paid_on, p.period_from, p.method_id, p.result, p.amount_minor FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id
         LEFT JOIN LATERAL (SELECT source_key FROM platform.import_record WHERE target_id = p.id AND file = 'payments' LIMIT 1) r ON true
         WHERE a.club_id = $1 AND p.cause = 'recurring' AND coalesce(p.period_from, p.paid_on) BETWEEN $2 AND $3 ORDER BY p.paid_on, p.created_at, p.id",
    )
    .bind(club.id)
    .bind(first)
    .bind(last)
    .fetch_all(&mut *db)
    .await?;
    let same_month = run.is_none();
    let was: Vec<Was<Uuid>> = rows
        .iter()
        .enumerate()
        .map(|(n, r)| Was {
            line: n as u64,
            membership: r.membership_id,
            payer: r.account_id,
            // Another month has other days, so there only the membership counts.
            from: r.period_from.filter(|_| same_month),
            method: r.method_id,
            amount_minor: r.amount_minor,
            taken: if r.result == "declined" { ChargeTaken::Declined } else { ChargeTaken::Paid },
        })
        .collect();
    let would = match run {
        None => would(runs::work_out(db, &club, first, true, NewPayers::Named).await?.into_iter().map(|i| (i.account_id, i.method_id, i.lines)).collect()),
        Some(run) => {
            let items: Vec<(Uuid, Option<Uuid>, Value)> =
                sqlx::query_as("SELECT account_id, method_id, lines FROM billing.run_item WHERE run_id = $1").bind(run).fetch_all(&mut *db).await?;
            would(items)
        }
    };
    let ran_on = rows.iter().map(|r| r.paid_on).max().unwrap_or(first);
    let known = known(db, club.id, first, last, ran_on).await?;
    let compared = compare(&was, &would, &known);
    Ok(Some(LastRun { month: first, compared, keys: rows.into_iter().map(|r| r.source_key).collect() }))
}

/// What each membership would be charged, with tax, from the lines of the bills.
fn would(items: Vec<(Uuid, Option<Uuid>, Value)>) -> Vec<Would<Uuid>> {
    #[derive(Deserialize)]
    struct Line {
        net_minor: i64,
        tax_minor: i64,
        membership_id: Option<Uuid>,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
    }
    let mut out: Vec<Would<Uuid>> = Vec::new();
    let mut at: HashMap<(Uuid, Uuid), usize> = HashMap::new();
    for (payer, method, lines) in items {
        for l in serde_json::from_value::<Vec<Line>>(lines).unwrap_or_default() {
            let (Some(membership), Some(from), Some(to)) = (l.membership_id, l.from, l.to) else { continue };
            let n = *at.entry((membership, payer)).or_insert_with(|| {
                out.push(Would { membership, payer, from, to, method, amount_minor: 0 });
                out.len() - 1
            });
            let w = &mut out[n];
            (w.from, w.to, w.amount_minor) = (w.from.min(from), w.to.max(to), w.amount_minor + l.net_minor + l.tax_minor);
        }
    }
    out
}

/// What Harbor knows that rightly makes the two differ.
async fn known(db: &mut PgConnection, club: Uuid, first: NaiveDate, last: NaiveDate, ran_on: NaiveDate) -> Result<HashMap<Uuid, Vec<Reason>>> {
    let mut out: HashMap<Uuid, Vec<Reason>> = HashMap::new();
    let mut add = |id: Uuid, r: Reason| out.entry(id).or_default().push(r);
    let changed: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT m.id FROM memberships.membership m CROSS JOIN LATERAL billing.pays_with(m.id) w JOIN billing.payment_method p ON p.id = w.method_id
         WHERE m.club_id = $1 AND p.agreed_on > $2",
    )
    .bind(club)
    .bind(ran_on)
    .fetch_all(&mut *db)
    .await?;
    changed.into_iter().for_each(|(id,)| add(id, Reason::MethodChanged));
    let prices: Vec<(Uuid, NaiveDate, Option<NaiveDate>, i64)> = sqlx::query_as(
        "SELECT c.membership_id, c.starts_on, c.ends_on, c.amount_minor FROM memberships.brought_price c JOIN memberships.membership m ON m.id = c.membership_id WHERE m.club_id = $1 AND (c.ends_on IS NULL OR c.ends_on >= $2)",
    )
    .bind(club)
    .bind(first)
    .fetch_all(&mut *db)
    .await?;
    for (id, from, to, amount) in prices {
        add(id, if amount == 0 { Reason::FreePeriod { from, to } } else { Reason::PriceChanged { on: from } });
        // The usual price coming back is a change too.
        if let Some(to) = to {
            add(id, Reason::PriceChanged { on: to + Days::new(1) });
        }
    }
    let frozen: Vec<(Uuid, NaiveDate, Option<NaiveDate>)> =
        sqlx::query_as("SELECT f.membership_id, f.starts_on, f.ends_on FROM memberships.membership_freeze f JOIN memberships.membership m ON m.id = f.membership_id WHERE m.club_id = $1").bind(club).fetch_all(&mut *db).await?;
    frozen.into_iter().for_each(|(id, from, to)| add(id, Reason::Frozen { from, to }));
    let paid: Vec<PaidBefore> = sqlx::query_as(
        "SELECT p.membership_id, p.cause, p.period_from, p.period_to, p.amount_minor - p.refunded_minor AS amount_minor FROM billing.old_payment p JOIN memberships.membership m ON m.id = p.membership_id
         WHERE m.club_id = $1 AND p.result = 'paid' AND p.period_to >= $2 AND (p.cause <> 'recurring' OR p.period_from < $2)",
    )
    .bind(club)
    .bind(first)
    .fetch_all(&mut *db)
    .await?;
    for PaidBefore { membership_id: id, cause, period_from: from, period_to: to, amount_minor } in paid {
        match (cause.as_str(), to) {
            ("joining", _) => add(id, Reason::PaidOnJoining { amount_minor }),
            ("desk", _) => add(id, Reason::PaidAtDesk { amount_minor }),
            _ => {}
        }
        if let Some(through) = to.filter(|t| from.is_some_and(|f| f < first) || *t > last) {
            add(id, Reason::PaidAhead { through });
        }
    }
    // A bill that was settled for more than the payment had the rest from credit.
    let credit: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT i.membership_id, (i.amount_minor - i.open_minor - coalesce((SELECT sum(p.amount_minor) FROM billing.old_payment p WHERE p.result = 'paid'
             AND (p.invoice_id = i.id OR (p.invoice_id IS NULL AND p.membership_id = i.membership_id AND p.period_from = i.period_from))), 0))::bigint
         FROM billing.old_invoice i JOIN memberships.membership m ON m.id = i.membership_id WHERE m.club_id = $1 AND i.period_from BETWEEN $2 AND $3",
    )
    .bind(club)
    .bind(first)
    .bind(last)
    .fetch_all(&mut *db)
    .await?;
    credit.into_iter().filter(|c| c.1 > 0).for_each(|(id, amount_minor)| add(id, Reason::CreditUsed { amount_minor }));
    let ended: Vec<Known> = sqlx::query_as("SELECT id, ends_on FROM memberships.membership WHERE club_id = $1 AND ends_on >= $2")
        .bind(club)
        .bind(first - Months::new(1))
        .fetch_all(db)
        .await?;
    ended.into_iter().filter_map(|k| Some((k.id, k.ends_on?))).for_each(|(id, on)| add(id, Reason::Ended { on }));
    Ok(out)
}

/// The word a difference goes by where problems are listed.
pub fn problem(kind: LastRunKind) -> Option<&'static str> {
    match kind {
        LastRunKind::Same => None,
        LastRunKind::OtherMethod => Some("other_method"),
        LastRunKind::OtherAmount => Some("other_amount"),
        LastRunKind::OnlyThere => Some("missed"),
        LastRunKind::OnlyHere => Some("one_too_many"),
        LastRunKind::TwiceThere => Some("taken_twice"),
    }
}

#[derive(Serialize, ToSchema)]
pub struct LastRunDifference {
    pub kind: LastRunKind,
    pub membership_id: Option<Uuid>,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub plan: Option<String>,
    /// What the old system took, and what Harbor would.
    pub there_minor: i64,
    pub here_minor: i64,
    pub there_method: Option<String>,
    pub here_method: Option<String>,
    /// The old system's own numbers for its payments.
    pub payments: Vec<String>,
    /// What explains it. Without one somebody has to look.
    pub reason: Option<Reason>,
}

#[derive(Serialize, ToSchema)]
pub struct LastRunCompared {
    /// The month of the old system's last run.
    pub month: NaiveDate,
    pub same: i64,
    pub explained: i64,
    pub unexplained: i64,
    pub there_minor: i64,
    pub here_minor: i64,
    pub currency: String,
    /// Everything that is not the same, what nobody can explain first.
    pub differences: Vec<LastRunDifference>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Against {
    /// A run Harbor has worked out, such as its first one. Without it, Harbor works out the month of the old run.
    pub run_id: Option<Uuid>,
}

/// What Harbor would charge, held against the last run of the old system.
#[utoipa::path(get, path = "/v1/clubs/{id}/moving/last-run", operation_id = "compareLastRun", tag = "Moving payments", params(("id" = Uuid, Path), Against),
    responses((status = 200, body = LastRunCompared), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<Against>) -> Result<Json<LastRunCompared>> {
    caller.need_at("billing.read", id)?;
    let mut db = one_moment(&app.pool).await?;
    if let Some(run) = q.run_id {
        let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1").bind(run).fetch_optional(&mut *db).await?;
        if club != Some(id) {
            return Err(Error::not_found("billing run"));
        }
    }
    let run = hold(&mut db, id, q.run_id).await?.ok_or_else(|| Error::not_found("run of the old system"))?;
    let club = settings::as_it_is(&mut db, id).await?;
    let names: HashMap<Uuid, (Option<Uuid>, Option<String>)> = {
        let sql = format!("SELECT a.id, a.person_id, {} FROM billing.account a WHERE a.club_id = $1", crate::billing::ledger::PAYER);
        let rows: Vec<(Uuid, Option<Uuid>, Option<String>)> = sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_all(&mut *db).await?;
        let to_come = accounts::to_come(&mut db, id).await?.into_iter().map(|(id, c)| (id, (None, Some(c.name))));
        let people = accounts::people_to_come(&mut db, id).await?.into_iter().map(|(id, (person, name))| (id, (Some(person), Some(name))));
        rows.into_iter().map(|(id, person, name)| (id, (person, name))).chain(to_come).chain(people).collect()
    };
    let plans: HashMap<Uuid, String> =
        sqlx::query_as("SELECT m.id, p.name FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id WHERE m.club_id = $1")
            .bind(id)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
    let methods: HashMap<Uuid, String> = sqlx::query_as(
        "SELECT p.id, coalesce(p.label, p.kind) FROM billing.payment_method p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    let mut out = LastRunCompared {
        month: run.month,
        same: 0,
        explained: 0,
        unexplained: 0,
        there_minor: 0,
        here_minor: 0,
        currency: club.currency,
        differences: Vec::new(),
    };
    for c in run.compared {
        out.there_minor += c.there_minor;
        out.here_minor += c.here_minor;
        match (c.kind, &c.reason) {
            (LastRunKind::Same, _) => {
                out.same += 1;
                continue;
            }
            (_, Some(_)) => out.explained += 1,
            (_, None) => out.unexplained += 1,
        }
        let (person_id, payer) = names.get(&c.payer).cloned().unwrap_or_default();
        let label = |m: Option<Uuid>| m.and_then(|m| methods.get(&m).cloned());
        out.differences.push(LastRunDifference {
            kind: c.kind,
            membership_id: c.membership,
            account_id: c.payer,
            person_id,
            payer,
            plan: c.membership.and_then(|m| plans.get(&m).cloned()),
            there_minor: c.there_minor,
            here_minor: c.here_minor,
            there_method: label(c.there_method),
            here_method: label(c.here_method),
            payments: c.lines.iter().filter_map(|n| run.keys.get(*n as usize).cloned().flatten()).collect(),
            reason: c.reason,
        });
    }
    out.differences.sort_by_key(|d| (d.reason.is_some(), d.kind, std::cmp::Reverse((d.there_minor - d.here_minor).abs())));
    Ok(Json(out))
}
