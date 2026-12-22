//! Whether a run left anybody out. It counts the days of every membership one by one and does not
//! use what the run worked out, so a mistake there cannot hide itself here.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use chrono::NaiveDate;
use harbor_core::membership::{Cadence, Item, Life, State as Is, due, once};
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::ledger::PAYER;
use super::owed::{AT_CLUB, billed_once, once_key};
use super::runs::Tally;
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::memberships::known;

#[derive(Serialize, ToSchema)]
pub struct RunCheck {
    /// Every membership that runs on some day of the month. Each is in exactly one of the three lists.
    pub memberships: i64,
    /// Billed for the whole month: `paid`, `on_its_way`, or `invoiced` when it is paid later.
    pub billed: Vec<Tally>,
    /// Nothing to bill, for a reason: `frozen`, `endless_freeze` when nothing says until when, `free`, `paid_ahead`, or
    /// `billed_before` by another system.
    pub excused: Vec<Tally>,
    /// The names behind a freeze that nothing ends, also when a fee was billed for it. They are in one of the other lists too.
    pub endless_freezes: Vec<LeftOver>,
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
    /// `not_billed`, `other_system` when nobody confirmed yet that Harbor charges this payer, `no_price` when nothing says what it costs,
    /// `not_paid`, `unknown` when the provider never said what became of a charge, `paid_too_much`, or `cost_changed` when something
    /// changed after the days were billed. The amount is then what is still owed, or below zero what is to be given back.
    pub reason: String,
    /// The days of the month nobody was billed for.
    pub days: i64,
    pub amount_minor: i64,
    pub note: Option<String>,
}

#[derive(FromRow)]
struct About {
    id: Uuid,
    account_id: Uuid,
    person_id: Option<Uuid>,
    payer: Option<String>,
    /// The first day Harbor bills it, after another system did.
    harbor_from: Option<NaiveDate>,
    note: Option<String>,
}

/// Days that were billed, or something owed once, and what became of the money.
#[derive(FromRow)]
struct Stretch {
    membership_id: Uuid,
    /// For something owed once, which has no days of its own.
    once_key: Option<String>,
    addon_id: Option<Uuid>,
    first_day: NaiveDate,
    last_day: NaiveDate,
    billed_by: String,
    amount_minor: Option<i64>,
    /// The invoices it is on: one for each payer.
    invoices: Vec<Uuid>,
}

#[derive(FromRow)]
struct Standing {
    id: Uuid,
    total_minor: i64,
    open_minor: i64,
    /// The payer gets an invoice and pays it later.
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
        "SELECT m.id, m.account_id, a.person_id, {PAYER} AS payer, billing.harbor_from(m.id) AS harbor_from,
           (SELECT i.note FROM billing.run_item i WHERE i.run_id = $4 AND m.id = ANY(i.memberships) AND i.note IS NOT NULL LIMIT 1) AS note
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
         WHERE {AT_CLUB} AND m.starts_on <= $3 AND (m.ends_on IS NULL OR m.ends_on >= $2) AND NOT (m.state = 'ended' AND m.ends_on IS NULL) ORDER BY payer, m.id"
    );
    let abouts: Vec<About> = sqlx::query_as(fixed(members)).bind(club).bind(first).bind(last).bind(run).fetch_all(&mut *db).await?;
    let ids: Vec<Uuid> = abouts.iter().map(|a| a.id).collect();
    let mut abouts: HashMap<Uuid, About> = abouts.into_iter().map(|a| (a.id, a)).collect();
    let mut by: HashMap<Uuid, Vec<Stretch>> = HashMap::new();
    let mut out = RunCheck { memberships: 0, billed: Vec::new(), excused: Vec::new(), endless_freezes: Vec::new(), listed: Vec::new() };
    let (mut billed, mut excused) = (BTreeMap::new(), BTreeMap::new());
    for some in ids.chunks(500) {
        let found = stretches(db, some).await?;
        let standings = standings(db, found.iter().flat_map(|s| s.invoices.iter().copied()).collect()).await?;
        for s in found {
            by.entry(s.membership_id).or_default().push(s);
        }
        let all = known(db, some).await?;
        let done = billed_once(db, &all).await?;
        let endless: HashSet<Uuid> = sqlx::query_scalar("SELECT membership_id FROM memberships.endless_freeze WHERE membership_id = ANY($1)")
            .bind(some)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
        for k in all {
            let days: Vec<NaiveDate> =
                first.iter_days().take_while(|d| *d <= last).filter(|d| runs(&k.life, *d) && k.life.term_on(*d).club_id == club).collect();
            let harbor_from = abouts.get(&k.membership_id).and_then(|a| a.harbor_from).unwrap_or(NaiveDate::MIN);
            let fees = once(&k.life, first.max(harbor_from), last).into_iter().filter(|l| l.club_id == club);
            let (paid, open): (Vec<_>, Vec<_>) = fees.partition(|l| matches!(&l.item, Item::Once { change_id, .. } if done.contains(&once_key(*change_id))));
            let sum = |lines: &[harbor_core::membership::Line]| lines.iter().map(|l| l.amount_minor).sum::<i64>();
            let m = Member { life: &k.life, days: &days, billed_through: k.billed_through, harbor_from, fees: sum(&paid), open_fees: sum(&open) };
            let fees: Vec<String> = k.life.charges.iter().filter(|c| c.on >= first && c.on <= last).map(|c| once_key(c.change_id)).collect();
            let mut known = by.remove(&k.membership_id).unwrap_or_default();
            known.retain(|s| s.once_key.as_ref().is_none_or(|o| fees.contains(o)));
            let Some(place) = place(&m, &known, &standings, (first, last)) else { continue };
            let Some(about) = abouts.remove(&k.membership_id) else { continue };
            out.memberships += 1;
            let left = |reason: &str, days: i64, amount_minor: i64| LeftOver {
                membership_id: k.membership_id,
                account_id: about.account_id,
                person_id: about.person_id,
                payer: about.payer.clone(),
                plan: k.life.term_on(last).plan.clone(),
                reason: reason.into(),
                days,
                amount_minor,
                note: about.note.clone(),
            };
            let frozen = days.iter().filter(|d| k.life.freeze_on(**d).is_some()).count() as i64;
            let endless = frozen > 0 && endless.contains(&k.membership_id);
            if endless {
                out.endless_freezes.push(left("endless_freeze", frozen, 0));
            }
            match place {
                Place::Excused("frozen") if endless => tally(&mut excused, "endless_freeze", 0),
                Place::Billed(key, amount) => tally(&mut billed, key, amount),
                Place::Excused(key) => tally(&mut excused, key, 0),
                Place::Listed(reason, days, amount_minor) => out.listed.push(left(reason, days, amount_minor)),
            }
        }
    }
    for names in [&mut out.listed, &mut out.endless_freezes] {
        names.sort_by(|a, b| (&a.payer, a.membership_id).cmp(&(&b.payer, b.membership_id)));
    }
    let listed = |all: BTreeMap<&str, (i64, i64)>| all.into_iter().map(|(key, (count, amount_minor))| Tally { key: key.into(), count, amount_minor }).collect();
    // A whole club may wait for its move, and must not hide whoever was really missed.
    out.listed.sort_by_key(|l| l.reason == "other_system");
    out.billed = listed(billed);
    out.excused = listed(excused);
    Ok(out)
}

async fn stretches(db: &mut PgConnection, memberships: &[Uuid]) -> Result<Vec<Stretch>> {
    Ok(sqlx::query_as(
        "SELECT d.membership_id, NULL::text AS once_key, d.addon_id, d.first_day, d.last_day, d.billed_by, d.amount_minor,
           ARRAY(SELECT DISTINCT l.invoice_id FROM billing.invoice_line l WHERE l.billed_days_id = d.id) AS invoices
         FROM billing.billed_days d WHERE d.membership_id = ANY($1)
         UNION ALL
         SELECT l.membership_id, l.once_key, NULL, i.issued_on, i.issued_on, 'harbor', NULL, ARRAY[i.id]
         FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.membership_id = ANY($1) AND l.once_key LIKE 'once:%'
         ORDER BY 1, 4",
    )
    .bind(memberships)
    .fetch_all(db)
    .await?)
}

async fn standings(db: &mut PgConnection, invoices: Vec<Uuid>) -> Result<HashMap<Uuid, Standing>> {
    let rows: Vec<Standing> = sqlx::query_as(
        "SELECT s.id, s.total_minor, s.open_minor, a.collect = 'invoice' AS later,
           EXISTS (SELECT 1 FROM billing.payment p WHERE p.invoice_id = s.id AND p.state IN ('sent', 'pending')) AS moving,
           EXISTS (SELECT 1 FROM billing.payment p WHERE p.invoice_id = s.id AND p.state = 'unknown') AS unknown,
           (SELECT coalesce(sum(p.taken_minor), 0) FROM billing.payment p WHERE p.invoice_id = s.id AND p.cause = 'run' AND p.state = 'paid') > s.total_minor AS too_much
         FROM billing.invoice_standing s JOIN billing.account a ON a.id = s.account_id WHERE s.id = ANY($1)",
    )
    .bind(invoices)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|s| (s.id, s)).collect())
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

struct Member<'a> {
    life: &'a Life,
    /// The days of the month it runs at this club.
    days: &'a [NaiveDate],
    billed_through: Option<NaiveDate>,
    /// Extras and what is owed once were the other system's before this day.
    harbor_from: NaiveDate,
    /// What was billed of what is owed once this month, and what was not.
    fees: i64,
    open_fees: i64,
}

fn runs(life: &Life, day: NaiveDate) -> bool {
    life.void_from.is_none() && matches!(life.state_on(day), Is::Active | Is::Frozen)
}

/// What the days of a stretch cost by what is known now.
fn cost(life: &Life, s: &Stretch) -> i64 {
    let ours = |item: &Item| match item {
        Item::Addon { id, .. } => s.addon_id == Some(*id),
        _ => s.addon_id.is_none(),
    };
    due(life, s.first_day, s.last_day, 1).iter().filter(|l| ours(&l.item)).map(|l| l.amount_minor + l.company_minor).sum()
}

/// None when there is nothing to say: it ran on no day here and was billed for none.
fn place(m: &Member, known: &[Stretch], standings: &HashMap<Uuid, Standing>, (first, last): (NaiveDate, NaiveDate)) -> Option<Place> {
    let begins = known.iter().filter(|s| s.once_key.is_none() && s.addon_id.is_none()).map(|s| s.first_day).min();
    // Days before the first stretch on record are covered only as far as the membership is said to be paid.
    let ahead = |day: NaiveDate| m.billed_through.is_some_and(|b| day <= b) && begins.is_none_or(|b| day < b);
    let on_record =
        |addon: Option<Uuid>, day: NaiveDate| known.iter().any(|s| s.once_key.is_none() && s.addon_id == addon && s.first_day <= day && day <= s.last_day);
    let plan_covered = |day: NaiveDate| {
        // What is paid once is paid on its first day.
        let once = m.life.term_on(day).cadence == Cadence::Once;
        let day = if once { m.life.cadence_began(day) } else { day };
        if once && day < m.harbor_from {
            return true;
        }
        on_record(None, day) || ahead(day)
    };
    let extras_covered = |day: NaiveDate| {
        if day < m.harbor_from {
            return true;
        }
        let frozen = m.life.freeze_on(day).is_some();
        let owed = m.life.addons_on(day).filter(|a| a.while_frozen || !frozen);
        owed.into_iter().all(|a| {
            let paid_on = if a.cadence == Cadence::Once { a.from.max(m.life.starts_on) } else { day };
            paid_on < m.harbor_from || on_record(Some(a.id), paid_on)
        })
    };
    let missing = m.days.iter().filter(|d| !plan_covered(**d) || !extras_covered(**d)).count() as i64;
    if missing > 0 || m.open_fees > 0 {
        return Some(Place::Listed(if m.harbor_from > last { "other_system" } else { "not_billed" }, missing, m.open_fees));
    }
    // No price is not the same as a price of nothing.
    let unpriced = m.days.iter().filter(|d| m.life.freeze_on(**d).is_none() && m.life.base_on(**d).is_none()).count() as i64;
    if unpriced > 0 {
        return Some(Place::Listed("no_price", unpriced, 0));
    }
    let here: Vec<&Stretch> = known.iter().filter(|s| s.once_key.is_some() || (s.first_day <= last && s.last_day >= first)).collect();
    let ours = || here.iter().filter(|s| s.billed_by == "harbor");
    if m.days.is_empty() && m.fees == 0 && ours().all(|s| s.amount_minor.unwrap_or(0) == 0) {
        return None;
    }
    let owed = m.fees + ours().filter_map(|s| s.amount_minor).sum::<i64>();
    if ours().any(|s| s.amount_minor.unwrap_or(0) > 0 && s.invoices.is_empty()) {
        return Some(Place::Listed("not_billed", 0, owed));
    }
    let ids: HashSet<Uuid> = ours().flat_map(|s| s.invoices.iter().copied()).collect();
    let bills: Vec<&Standing> = ids.iter().filter_map(|i| standings.get(i)).collect();
    let open: i64 = bills.iter().map(|b| b.open_minor).sum();
    if bills.iter().any(|b| b.too_much) {
        return Some(Place::Listed("paid_too_much", 0, bills.iter().map(|b| b.total_minor).sum()));
    }
    if bills.iter().any(|b| b.unknown) {
        return Some(Place::Listed("unknown", 0, open));
    }
    let off: Vec<i64> = ours().filter(|s| s.once_key.is_none()).map(|s| cost(m.life, s) - s.amount_minor.unwrap_or(0)).filter(|o| *o != 0).collect();
    if !off.is_empty() {
        return Some(Place::Listed("cost_changed", 0, off.iter().sum()));
    }
    if owed > 0 {
        return Some(match (open, bills.iter().all(|b| b.later || b.open_minor == 0), bills.iter().all(|b| b.moving || b.later || b.open_minor == 0)) {
            (0, _, _) => Place::Billed("paid", owed),
            (_, true, _) => Place::Billed("invoiced", owed),
            (_, _, true) => Place::Billed("on_its_way", owed),
            _ => Place::Listed("not_paid", 0, open),
        });
    }
    Some(Place::Excused(if here.iter().any(|s| s.billed_by != "harbor") {
        "billed_before"
    } else if here.is_empty() {
        "paid_ahead"
    } else if m.days.iter().any(|d| m.life.freeze_on(*d).is_some()) {
        "frozen"
    } else {
        "free"
    }))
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
