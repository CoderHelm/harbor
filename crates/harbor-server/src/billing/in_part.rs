//! Months, or years that are paid at once, of which another system billed the first days while somebody pays a fixed amount. Harbor
//! bills the rest once a person has said how much of that amount was on the bill there.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{Days, Months, NaiveDate};
use harbor_core::membership::Cadence;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::invoices::{self, reason};
use super::ledger::PAYER;
use super::missed::{self, BilledMonth, Held};
use super::owed::{self, For, Owed, month_of};
use super::payments::{NOT_OURS, PAID_THERE};
use super::runs::payers_of;
use super::said_paid::SAID_PAID;
use super::settings::Club;
use super::stops;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

/// Why such a membership is not billed.
pub const WAITS: &str = "The old system billed the first days of this month or year. Say how much of the fixed amount was in that bill.";
/// The same beside the month in a list.
pub(super) const ANSWER: &str = "Waits for an answer.";

/// Somebody who pays a fixed amount, when nobody knows how much of it was billed already.
pub(super) struct NotSaid {
    pub account_id: Uuid,
    pub of_minor: i64,
    /// The last of the days the other system billed.
    pub until: NaiveDate,
}

/// Who that is, by the place of the days in `owed`.
pub(super) async fn open(db: &mut PgConnection, owed: &[&Owed]) -> Result<BTreeMap<usize, Vec<NotSaid>>> {
    let mut out: BTreeMap<usize, Vec<NotSaid>> = BTreeMap::new();
    let asked: Vec<(usize, &&Owed)> = owed.iter().enumerate().filter(|(_, o)| o.what == For::Plan && o.from > o.period.0 && o.amount() != 0).collect();
    if asked.is_empty() {
        return Ok(out);
    }
    let of = |day: fn(&Owed) -> NaiveDate| asked.iter().map(|(_, o)| day(o)).collect::<Vec<_>>();
    let found: Vec<(i64, Uuid, i64, NaiveDate)> = sqlx::query_as(
        "SELECT x.n, q.account_id, q.of_minor, x.until FROM (
           SELECT x.n, x.id, x.first, x.day, billing.there_until(x.id, x.first, x.last) AS until FROM unnest($1::bigint[], $2::uuid[], $3::date[], $4::date[], $5::date[]) x(n, id, first, last, day)
           WHERE EXISTS (SELECT 1 FROM billing.split s WHERE s.membership_id = x.id AND s.amount_minor > 0) OFFSET 0) x
         CROSS JOIN LATERAL billing.not_said(x.id, x.first, x.until, x.day) q WHERE x.until IS NOT NULL",
    )
    .bind(asked.iter().map(|(n, _)| *n as i64).collect::<Vec<_>>())
    .bind(asked.iter().map(|(_, o)| o.membership_id).collect::<Vec<_>>())
    .bind(of(|o| o.period.0))
    .bind(of(|o| o.period.1))
    .bind(of(|o| o.from))
    .fetch_all(db)
    .await?;
    for (n, account_id, of_minor, until) in found {
        out.entry(n as usize).or_default().push(NotSaid { account_id, of_minor, until });
    }
    Ok(out)
}

/// What was said of the periods these memberships are billed for, by the person or company that pays.
pub(super) async fn said(db: &mut PgConnection, memberships: &[Uuid]) -> Result<Vec<(Uuid, Uuid, NaiveDate, i64)>> {
    Ok(sqlx::query_as(
        "SELECT DISTINCT ON (p.membership_id, w.payer, p.period_start) p.membership_id, w.payer, p.period_start, p.amount_minor
         FROM billing.billed_in_part p JOIN billing.account a ON a.id = p.account_id CROSS JOIN LATERAL (SELECT coalesce(a.person_id, a.company_id, a.id) AS payer) w
         WHERE p.membership_id = ANY($1) ORDER BY p.membership_id, w.payer, p.period_start, p.until DESC",
    )
    .bind(memberships)
    .fetch_all(db)
    .await?)
}

/// What is left of a month for a membership that Harbor has not billed since the other system did. It is known from the switch on,
/// before any run has met it.
pub(super) struct Rest {
    pub club_id: Uuid,
    pub membership_id: Uuid,
    pub month: NaiveDate,
    pub owed: Vec<Owed>,
}

pub(super) async fn rests(db: &mut PgConnection, club: Option<Uuid>, only: Option<Uuid>) -> Result<Vec<Rest>> {
    let found: Vec<(Uuid, Uuid, NaiveDate, NaiveDate)> = sqlx::query_as(
        "SELECT m.club_id, m.id, d.day, platform.today(m.club_id) FROM (
             SELECT m.id, m.club_id, a.person_id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
             WHERE ($1::uuid IS NULL OR m.club_id = $1) AND ($2::uuid IS NULL OR m.id = $2) AND EXISTS (SELECT 1 FROM billing.split s WHERE s.membership_id = m.id AND s.amount_minor > 0) OFFSET 0) m
           CROSS JOIN LATERAL (SELECT billing.there_until(m.id, '-infinity', 'infinity') AS day OFFSET 0) d
         WHERE d.day IS NOT NULL AND platform.billed_by_harbor(m.club_id, m.person_id) AND platform.harbor_began(m.club_id, m.person_id)
           AND NOT EXISTS (SELECT 1 FROM billing.billed_days b WHERE b.membership_id = m.id AND b.addon_id IS NULL AND b.billed_by = 'harbor' AND b.first_day > d.day)
         ORDER BY m.id",
    )
    .bind(club)
    .bind(only)
    .fetch_all(&mut *db)
    .await?;
    let asked: Vec<(Uuid, NaiveDate, Uuid)> = found
        .into_iter()
        .filter_map(|(club, id, until, today)| {
            Some((club, month_of(until.checked_add_days(Days::new(1))?).0, id)).filter(|a| a.1 <= month_of(today).0 + Months::new(1))
        })
        .collect();
    let owed = owed::each(db, &asked).await?;
    let rest = |((club_id, month, membership_id), mut owed): ((Uuid, NaiveDate, Uuid), Vec<Owed>)| {
        owed.retain(|o| month_of(o.from).0 == month && o.what != For::Once(membership_id) && o.amount() != 0);
        (!owed.is_empty()).then_some(Rest { club_id, membership_id, month, owed })
    };
    Ok(asked.into_iter().zip(owed).filter_map(rest).collect())
}

/// A month that another system billed in part, when somebody pays a fixed amount of it.
#[derive(Serialize, ToSchema)]
pub struct BilledInPart {
    pub membership_id: Uuid,
    /// The first day of the month that the rest belongs to. `billRestOfMonth` takes it.
    pub month: NaiveDate,
    pub club_id: Uuid,
    pub person_id: Option<Uuid>,
    /// Whoever holds the membership.
    pub person: Option<String>,
    pub plan: String,
    /// It is paid by the year, so the fixed amounts are for the year and not for the month.
    pub yearly: bool,
    /// The whole month or year.
    pub period_from: NaiveDate,
    pub period_to: NaiveDate,
    /// The last day the other system billed.
    pub billed_to: NaiveDate,
    /// What the days that are left cost, whoever pays them and without tax that is added.
    pub amount_minor: i64,
    pub currency: String,
    /// Everybody who pays a fixed amount.
    pub parts: Vec<PartNotSaid>,
    /// Why it cannot be billed right now, whatever the answer. Empty when it can.
    pub cannot_bill: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PartNotSaid {
    pub account_id: Uuid,
    pub payer: Option<String>,
    /// The fixed amount for the whole month or year.
    pub of_minor: i64,
    /// How much of it the other system billed, by its files. Empty when they don't say it beyond doubt.
    pub in_files_minor: Option<i64>,
}

#[derive(FromRow)]
struct Payer {
    id: Uuid,
    name: Option<String>,
    ours: bool,
    paid_there: bool,
    said_paid: bool,
}

/// The months of a club that wait for this answer. `listed` are the ones that are on its list of months not billed.
pub(super) async fn of_club(db: &mut PgConnection, club: &Club, listed: Vec<Rest>) -> Result<Vec<BilledInPart>> {
    let mut all = listed;
    let seen: HashSet<(Uuid, NaiveDate)> = all.iter().map(|r| (r.membership_id, r.month)).collect();
    all.extend(rests(db, Some(club.id), None).await?.into_iter().filter(|r| !seen.contains(&(r.membership_id, r.month))));
    let (places, owed): (Vec<usize>, Vec<&Owed>) = all.iter().enumerate().flat_map(|(n, r)| r.owed.iter().map(move |o| (n, o))).unzip();
    let mut found: BTreeMap<usize, (&Owed, Vec<NotSaid>)> = BTreeMap::new();
    for (at, open) in open(db, &owed).await? {
        found.entry(places[at]).or_insert((owed[at], open));
    }
    let asked: Vec<(Uuid, &NotSaid, NaiveDate)> = found.values().flat_map(|(o, open)| open.iter().map(|p| (o.membership_id, p, o.period.0))).collect();
    let in_files = in_files(db, &asked).await?;
    let ids: Vec<Uuid> = found.values().flat_map(|(o, open)| open.iter().map(|p| p.account_id).chain([o.account_id])).collect();
    let sql = format!(
        "SELECT a.id, {PAYER} AS name, platform.may_charge(a.club_id, a.person_id) AS ours, billing.paid_there(a.id) AS paid_there, billing.said_paid_to(a.id) IS NOT NULL AS said_paid FROM billing.account a WHERE a.id = ANY($1)"
    );
    let payers: Vec<Payer> = sqlx::query_as(fixed(sql)).bind(ids).fetch_all(&mut *db).await?;
    let payers: HashMap<Uuid, Payer> = payers.into_iter().map(|p| (p.id, p)).collect();
    let mut out: Vec<BilledInPart> = Vec::with_capacity(found.len());
    for (n, (o, open)) in &found {
        let rest = &all[*n];
        let why = payers
            .get(&o.account_id)
            .and_then(|p| if !p.ours { Some(NOT_OURS) } else { p.paid_there.then_some(if p.said_paid { SAID_PAID } else { PAID_THERE }) });
        out.push(BilledInPart {
            membership_id: o.membership_id,
            month: rest.month,
            club_id: rest.club_id,
            person_id: o.person_id,
            person: o.person.clone(),
            plan: o.plan.clone(),
            yearly: o.cadence == Cadence::Yearly,
            period_from: o.period.0,
            period_to: o.period.1,
            billed_to: open.iter().map(|p| p.until).max().unwrap_or(o.period.0),
            amount_minor: rest.owed.iter().map(Owed::amount).sum(),
            currency: club.currency.clone(),
            parts: open
                .iter()
                .map(|p| PartNotSaid {
                    account_id: p.account_id,
                    payer: payers.get(&p.account_id).and_then(|a| a.name.clone()),
                    of_minor: p.of_minor,
                    in_files_minor: in_files.get(&(o.membership_id, p.account_id)).copied(),
                })
                .collect(),
            cannot_bill: why.map(Into::into),
        });
    }
    let name = |b: &BilledInPart| b.person.as_ref().map(|p| p.to_lowercase());
    out.sort_by_key(|b| (b.month, name(b), b.membership_id));
    Ok(out)
}

/// What the files say was billed of each amount. Only one bill of just this payer, membership and days says it, or one payment when
/// there are no bills. Nothing may have been given back or disputed, and a bill and its payment have to say the same.
async fn in_files(db: &mut PgConnection, asked: &[(Uuid, &NotSaid, NaiveDate)]) -> Result<HashMap<(Uuid, Uuid), i64>> {
    let found: Vec<(Uuid, Uuid, i64)> = sqlx::query_as(
        "SELECT x.id, x.account_id, x.minor FROM (
           SELECT x.id, x.account_id, x.most, CASE WHEN b.many = 1 AND b.sure AND (p.many = 0 OR p.many = 1 AND p.sure AND p.minor = b.minor) THEN b.minor WHEN b.many = 0 AND p.many = 1 AND p.sure THEN p.minor END AS minor
           FROM unnest($1::uuid[], $2::uuid[], $3::bigint[], $4::date[], $5::date[]) x(id, account_id, most, first, until)
           CROSS JOIN LATERAL (
             SELECT count(*) AS many, min(i.amount_minor) AS minor, coalesce(bool_and(i.membership_id IS NOT NULL AND i.period_from >= x.first AND i.period_to = x.until), false) AS sure
             FROM billing.old_invoice i WHERE i.account_id = x.account_id AND (i.membership_id = x.id OR i.membership_id IS NULL)
               AND CASE WHEN i.period_from IS NULL THEN i.issued_on BETWEEN x.first - 31 AND x.until ELSE i.period_from <= x.until AND i.period_to >= x.first END) b
           CROSS JOIN LATERAL (
             SELECT count(*) AS many, min(p.amount_minor) AS minor,
               coalesce(bool_and(p.membership_id IS NOT NULL AND p.cause = 'recurring' AND p.refunded_minor = 0 AND p.dispute IS NULL AND p.period_from >= x.first AND p.period_to = x.until), false) AS sure
             FROM billing.old_payment p WHERE p.account_id = x.account_id AND (p.membership_id = x.id OR p.membership_id IS NULL) AND p.result <> 'declined'
               AND CASE WHEN p.period_from IS NULL THEN p.paid_on BETWEEN x.first - 31 AND x.until ELSE p.period_from <= x.until AND p.period_to >= x.first END) p) x
         WHERE x.minor <= x.most",
    )
    .bind(asked.iter().map(|a| a.0).collect::<Vec<_>>())
    .bind(asked.iter().map(|a| a.1.account_id).collect::<Vec<_>>())
    .bind(asked.iter().map(|a| a.1.of_minor).collect::<Vec<_>>())
    .bind(asked.iter().map(|a| a.2).collect::<Vec<_>>())
    .bind(asked.iter().map(|a| a.1.until).collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().map(|(id, account, minor)| ((id, account), minor)).collect())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RestOfMonth {
    /// What `listUnbilledMonths` said the days that are left cost. Another amount is refused, so nobody is billed something else than was seen.
    pub amount_minor: i64,
    /// Everybody who pays a fixed amount, as `listUnbilledMonths` named them.
    pub parts: Vec<PartSaid>,
    /// How you know. It is kept in Activity with your name.
    pub reason: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PartSaid {
    pub account_id: Uuid,
    /// The whole fixed amount, as it was shown. Another amount is refused.
    pub of_minor: i64,
    /// How much of it the other system billed for the first days, whether it is paid or not and without what was given back. 0 when it billed none.
    pub billed_minor: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RestWish {
    /// What `listUnbilledMonths` said the days that are left cost.
    pub amount_minor: i64,
    /// Everybody who pays a fixed amount, as `listUnbilledMonths` named them.
    pub parts: Vec<PartSaid>,
}

#[derive(Serialize, ToSchema)]
pub struct WhoPaysRest {
    /// What each payer would be billed, without tax that is added. Whoever pays a fixed amount is here also when nothing is left of it.
    pub payers: Vec<PaysRest>,
    pub currency: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PaysRest {
    pub account_id: Uuid,
    pub payer: Option<String>,
    pub amount_minor: i64,
}

/// Writes down what was said, when it answers exactly what is asked now.
async fn say(tx: &mut PgConnection, it: &Held, parts: &[PartSaid], why: &str, actor: &Value) -> Result<()> {
    let owed: Vec<&Owed> = it.month.owed.iter().map(|o| &o.1).collect();
    let mut asked: BTreeMap<(Uuid, NaiveDate), NotSaid> = BTreeMap::new();
    for (at, open) in open(tx, &owed).await? {
        for p in open {
            let until = asked.get(&(p.account_id, owed[at].period.0)).map_or(p.until, |a| a.until.max(p.until));
            asked.insert((p.account_id, owed[at].period.0), NotSaid { until, ..p });
        }
    }
    if asked.is_empty() {
        return Err(Error::conflict("Nobody asks about this month any more. Look at it again."));
    }
    let told: HashMap<Uuid, &PartSaid> = parts.iter().map(|p| (p.account_id, p)).collect();
    let same = |((account, _), p): (&(Uuid, NaiveDate), &NotSaid)| told.get(account).is_some_and(|t| t.of_minor == p.of_minor);
    if told.len() != parts.len() || asked.len() != told.len() || !asked.iter().all(same) {
        return Err(Error::conflict("Who pays a fixed amount of this membership has changed, or how much. Look at it again."));
    }
    let person = it.month.owed.first().and_then(|o| o.1.person_id);
    for ((account, period), p) in asked {
        let billed = told[&account].billed_minor;
        if billed < 0 || billed > p.of_minor {
            return Err(Error::invalid("parts", "Enter an amount from zero up to the whole fixed amount."));
        }
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO billing.billed_in_part (id, membership_id, account_id, period_start, until, of_minor, amount_minor, reason, said_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
            .bind(id)
            .bind(it.month.membership_id)
            .bind(account)
            .bind(period)
            .bind(p.until)
            .bind(p.of_minor)
            .bind(billed)
            .bind(why)
            .bind(actor)
            .execute(&mut *tx)
            .await?;
        let about = json!({ "club_id": it.club.id, "month": it.month.month, "account_id": account, "amount_minor": billed, "of_minor": p.of_minor, "currency": it.club.currency,
            "to": p.until, "with_id": id, "reason": why });
        audit(tx, actor, "membership.billed_in_part", ("membership", it.month.membership_id), person, None, Some(about)).await?;
        stops::here().await;
    }
    Ok(())
}

/// See what each payer would be billed for the rest of a month that another system billed in part. Nothing is written. Only a person can.
#[utoipa::path(post, path = "/v1/billing/unbilled/{membership_id}/{month}/rest/preview", operation_id = "previewRestOfMonth", tag = "Billing",
    params(("membership_id" = Uuid, Path), ("month" = NaiveDate, Path, description = "A day of the month")), request_body = RestWish,
    responses((status = 200, body = WhoPaysRest), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, Path((id, month)): Path<(Uuid, NaiveDate)>, body: Sent<RestWish>) -> Result<Json<WhoPaysRest>> {
    caller.need_any(&["billing.read"])?;
    caller.need_any(&["billing.write"])?;
    caller.person()?;
    let Json(body) = body?;
    let mut tx = app.pool.begin().await?;
    let it = Box::pin(missed::held(&mut tx, &caller, id, month, false)).await?;
    missed::same(&it.club, &it.month, body.amount_minor)?;
    say(&mut tx, &it, &body.parts, "Preview", &caller.actor()).await?;
    let mut pays: BTreeMap<Uuid, i64> = BTreeMap::new();
    for (account, minor) in missed::shared_out(&mut tx, &it).await? {
        *pays.entry(account).or_default() += minor;
    }
    // A part can name the account of the club the membership came from, and the bill is for the one they have here.
    let behind = payers_of(&mut tx, &pays.keys().copied().chain(body.parts.iter().map(|p| p.account_id)).collect::<Vec<_>>()).await?;
    let fixed_ones: HashSet<Option<&Uuid>> = body.parts.iter().map(|p| behind.get(&p.account_id)).collect();
    for p in &body.parts {
        if !pays.keys().any(|a| behind.get(a) == behind.get(&p.account_id)) {
            pays.insert(p.account_id, 0);
        }
    }
    let fixed_ones: Vec<Uuid> = pays.keys().copied().filter(|a| fixed_ones.contains(&behind.get(a))).collect();
    let (accounts, minor): (Vec<Uuid>, Vec<i64>) = pays.into_iter().unzip();
    let sql = format!(
        "SELECT a.id AS account_id, {PAYER} AS payer, x.minor AS amount_minor FROM unnest($1::uuid[], $2::bigint[]) x(id, minor) JOIN billing.account a ON a.id = x.id
         ORDER BY a.id = ANY($3) DESC, a.id"
    );
    let payers = sqlx::query_as(fixed(sql)).bind(accounts).bind(minor).bind(fixed_ones).fetch_all(&mut *tx).await?;
    tx.rollback().await?;
    Ok(Json(WhoPaysRest { payers, currency: it.club.currency }))
}

/// Say how much of each fixed amount another system billed for the first days of a month, and bill the rest. It makes an invoice for
/// each payer and charges nobody. Only a person who signed in within the last ten minutes can do this.
#[utoipa::path(post, path = "/v1/billing/unbilled/{membership_id}/{month}/rest", operation_id = "billRestOfMonth", tag = "Billing",
    params(("membership_id" = Uuid, Path), ("month" = NaiveDate, Path, description = "A day of the month")), request_body = RestOfMonth,
    responses((status = 201, body = BilledMonth), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn bill(
    State(app): State<App>,
    caller: Caller,
    Path((id, month)): Path<(Uuid, NaiveDate)>,
    headers: HeaderMap,
    body: Sent<RestOfMonth>,
) -> Result<Answer> {
    caller.need_any(&["billing.read"])?;
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/unbilled/{id}/{month}/rest"));
    let tx = &mut change.tx;
    let it = Box::pin(missed::held(tx, &caller, id, month, false)).await?;
    missed::same(&it.club, &it.month, body.amount_minor)?;
    say(tx, &it, &body.parts, why, &caller.actor()).await?;
    let (made, version) = Box::pin(missed::bill_held(tx, &caller, it, body.amount_minor, None)).await?;
    stops::here().await;
    let mut invoices = Vec::with_capacity(made.len());
    for invoice in made {
        invoices.push(invoices::one(tx, invoice).await?);
    }
    let answer = Answer::new(StatusCode::CREATED, version, &BilledMonth { invoices })?;
    change.finish(&app, answer).await
}
