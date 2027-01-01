//! Months nobody was billed for. They wait until a person bills them or decides not to, also when later months were billed since.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::NaiveDate;
use harbor_core::money;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::fees::hold_people;
use super::invoices::{self, Invoice, Line, New, hold, limit, reason};
use super::ledger::PAYER;
use super::matching::MatchFind;
use super::owed::{self, For, Owed, month_of};
use super::payments::{NOT_OURS, PAID_THERE, PART_NOT_OURS, may_charge, paid_there};
use super::runs::{Before, Ways, books, dues, payers};
use super::said_paid::{self, SAID_PAID};
use super::settings::{self, Club};
use super::slips::{self, RaisedPrice};
use super::stops;
use super::tries::{self, Reach};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::{fixed, one_moment};
use crate::error::{Error, Problem, Result, Sent};
use crate::memberships::known;

/// So many are shown. How many there are is told as well.
const SHOWN: usize = 500;

/// Such days are on a bill from before, and the database keeps each day on one bill.
const GIVEN_BACK: &str =
    "Harbor gave these days back before the club returned to its old system, and they are owed again. Bill them there. Then choose not to bill them here.";

/// What a membership owes for one month and nobody was billed for. The fee on joining is by itself.
struct Month {
    club_id: Uuid,
    membership_id: Uuid,
    month: NaiveDate,
    joining_fee: bool,
    /// The run that left it out, while a run can still bill it.
    run_id: Option<Uuid>,
    /// Each with the row it waits in, once later days are billed.
    owed: Vec<(Option<Uuid>, Owed)>,
    /// Some of the days stand on a bill already and were given back, so no bill can have them again.
    billed_before: bool,
    /// What the same run left out of the months before. Once this month is settled, that run says nothing about them any more.
    before: Vec<Owed>,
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
    let mut reach = Reach::default();
    for h in tries::held(db, clubs, only).await? {
        for m in h.memberships.iter().filter(|m| only.is_none_or(|o| o == **m)) {
            if reach.asks(h.club_id, *m, h.month) {
                asked.push((h.club_id, h.month, *m));
                runs.push(h.run_id);
            }
        }
    }
    let mut out: BTreeMap<(NaiveDate, Uuid, Uuid, bool), Month> = BTreeMap::new();
    let mut add = |club_id: Uuid, run_id: Option<Uuid>, row: Option<Uuid>, o: Owed| {
        let (month, membership_id) = (month_of(o.from).0, o.membership_id);
        let joining_fee = o.what == For::Once(membership_id);
        let new = || Month { club_id, membership_id, month, joining_fee, run_id, owed: Vec::new(), billed_before: false, before: Vec::new() };
        out.entry((month, club_id, membership_id, joining_fee)).or_insert_with(new).owed.push((row, o));
    };
    let kept = owed::kept(db, clubs, only).await?;
    let mut seen: HashSet<(Uuid, For, NaiveDate)> = kept.iter().flat_map(|k| &k.1).map(|o| (o.membership_id, o.what, o.from)).collect();
    for ((a, run), found) in asked.iter().zip(runs).zip(owed::each(db, &asked).await?) {
        for o in found.into_iter().filter(|o| o.amount() != 0 && seen.insert((o.membership_id, o.what, o.from))) {
            add(a.0, Some(run), None, o);
        }
    }
    let mut again = HashSet::new();
    for (row, found) in kept {
        for o in found {
            if row.billed_before {
                again.insert((month_of(o.from).0, row.club_id, row.membership_id, false));
            }
            add(row.club_id, None, Some(row.id), o);
        }
    }
    for at in again {
        if let Some(m) = out.get_mut(&at) {
            m.billed_before = true;
        }
    }
    // One that is paid once is found before the days that come ahead of it.
    let mut months: Vec<Month> = out.into_values().collect();
    for m in &mut months {
        m.owed.sort_by_key(|o| o.1.from);
    }
    Ok(months)
}

/// A month of a membership that nobody was billed for.
#[derive(Serialize, ToSchema)]
pub struct UnbilledMonth {
    pub membership_id: Uuid,
    /// The first day of the month.
    pub month: NaiveDate,
    /// Whether this is the fee on joining, which is decided apart from the days of its month.
    pub joining_fee: bool,
    pub club_id: Uuid,
    pub account_id: Uuid,
    /// Whoever pays for the membership.
    pub payer: Option<String>,
    pub person_id: Option<Uuid>,
    /// Whoever holds it.
    pub person: Option<String>,
    pub plan: String,
    /// The days nobody was billed for. A year is owed whole from its first day.
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// What the days cost by what is known now, whoever pays it and without tax that is added.
    pub amount_minor: i64,
    pub currency: String,
    /// The run that left it out. Empty when no run waits for an answer about it, because later months were billed since or the days opened
    /// afterwards. The next run still bills it when it is at most one month back.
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
    /// How many there are. The oldest 500 are shown.
    pub count: i64,
    pub months: Vec<UnbilledMonth>,
}

/// The months nobody was billed for at a club, the oldest first. Each stays here until it is billed, costs nothing any more, or a
/// person decides not to bill it. Days that another system billed are never here.
#[utoipa::path(get, path = "/v1/billing/unbilled", operation_id = "listUnbilledMonths", tag = "Billing", params(MatchFind),
    responses((status = 200, body = UnbilledMonths), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<MatchFind>) -> Result<Json<UnbilledMonths>> {
    caller.need_at("billing.read", q.club_id)?;
    let mut db = one_moment(&app.pool).await?;
    let club = settings::as_it_is(&mut db, q.club_id).await?;
    let all = Box::pin(find(&mut db, Some(&[club.id]), None)).await?;
    let count = all.len() as i64;
    let all: Vec<Month> = all.into_iter().take(SHOWN).collect();
    #[derive(FromRow)]
    struct Payer {
        id: Uuid,
        name: Option<String>,
        ours: bool,
        paid_there: bool,
        said_paid: bool,
    }
    let sql = format!(
        "SELECT a.id, {PAYER} AS name, platform.may_charge(a.club_id, a.person_id) AS ours, billing.paid_there(a.id) AS paid_there, billing.said_paid_to(a.id) IS NOT NULL AS said_paid FROM billing.account a WHERE a.id = ANY($1)"
    );
    let ids: Vec<Uuid> = all.iter().flat_map(|m| m.owed.first()).map(|o| o.1.account_id).collect();
    let rows: Vec<Payer> = sqlx::query_as(fixed(sql)).bind(ids).fetch_all(&mut *db).await?;
    let payers: HashMap<Uuid, Payer> = rows.into_iter().map(|p| (p.id, p)).collect();
    let asked: Vec<(Uuid, NaiveDate)> = all.iter().map(|m| (m.membership_id, m.month)).collect();
    let waits = slips::waits(&mut db, club.id, &asked).await?;
    let mut months = Vec::with_capacity(all.len());
    for m in all {
        let (mut raised, large) = waits.get(&(m.membership_id, m.month)).cloned().unwrap_or_default();
        raised.retain(|r| (r.kind == slips::Kind::Joining) == m.joining_fee);
        let amount_minor = m.amount();
        let (from, to) = (m.owed.iter().map(|o| o.1.from).min().unwrap_or(m.month), m.owed.iter().map(|o| o.1.to).max().unwrap_or(m.month));
        let Some((_, first)) = m.owed.into_iter().next() else { continue };
        let payer = payers.get(&first.account_id);
        months.push(UnbilledMonth {
            membership_id: m.membership_id,
            month: m.month,
            joining_fee: m.joining_fee,
            club_id: m.club_id,
            account_id: first.account_id,
            payer: payer.and_then(|p| p.name.clone()),
            person_id: first.person_id,
            person: first.person,
            plan: first.plan,
            from,
            to,
            amount_minor,
            currency: club.currency.clone(),
            run_id: m.run_id,
            cannot_bill: if m.billed_before {
                Some(GIVEN_BACK)
            } else {
                payer.and_then(|p| if !p.ours { Some(NOT_OURS) } else { p.paid_there.then_some(if p.said_paid { SAID_PAID } else { PAID_THERE }) })
            }
            .map(Into::into),
            raised,
            large,
        });
    }
    Ok(Json(UnbilledMonths { count, months }))
}

/// Looks up the month again and holds everybody it is about: the payers, the people, the membership. Also says whether anything
/// else of the month still waits.
async fn held(
    tx: &mut PgConnection,
    caller: &Caller,
    membership: Uuid,
    month: NaiveDate,
    joining_fee: bool,
) -> Result<(Club, Month, HashMap<Uuid, invoices::Payer>, bool)> {
    let nothing = || Error::conflict("Nothing is left to decide for this month. It was billed since, or it costs nothing any more.");
    let may = |club| caller.need_of("billing.read", club, "membership").and_then(|()| caller.need_of("billing.write", club, "membership"));
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM memberships.membership WHERE id = $1").bind(membership).fetch_optional(&mut *tx).await?;
    let own = club.ok_or_else(|| Error::not_found("membership"))?;
    let month = month_of(month).0;
    let one = async |tx: &mut PgConnection| -> Result<Option<(Month, bool)>> {
        let mut all = Box::pin(find(tx, None, Some(membership))).await?;
        let Some(at) = all.iter().position(|m| m.month == month && m.joining_fee == joining_fee) else { return Ok(None) };
        let mut found = all.remove(at);
        let more = all.iter().any(|m| m.month == month);
        if !joining_fee {
            let older = all.into_iter().filter(|m| m.run_id.is_some() && m.club_id == found.club_id && m.month < month);
            found.before = older.flat_map(|m| m.owed).filter(|o| o.0.is_none()).map(|o| o.1).collect();
        }
        Ok(Some((found, more)))
    };
    let Some((before, _)) = one(tx).await? else {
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
    let (now, more) = one(tx).await?.ok_or_else(nothing)?;
    if now.club_id != club.id || self::who(tx, &club, &now).await?.iter().any(|a| !held.contains_key(a)) {
        return Err(Error::conflict("Somebody else is changing this right now. Try again."));
    }
    Ok((club, now, held, more))
}

/// Everybody who pays a part of it.
async fn who(tx: &mut PgConnection, club: &Club, m: &Month) -> Result<Vec<Uuid>> {
    let owed: Vec<Owed> = m.owed.iter().map(|o| o.1.clone()).collect();
    let mut out: Vec<Uuid> =
        dues(&owed, &payers(tx, club, &owed, Before::Bills(&[])).await?, &books(tx, club.id).await?, &Ways::default(), club).into_keys().map(|k| k.0).collect();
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

/// Writes down what became of the days, and of no others. The database keeps each day once, and no run bills one that is settled here.
async fn settle(tx: &mut PgConnection, m: &Month, more: bool, how: &str, why: Option<&str>, actor: &Value) -> Result<()> {
    let mut rows = HashSet::new();
    for (row, o) in &m.owed {
        let done = match (row, o.what) {
            (Some(id), _) if !rows.insert(*id) => continue,
            (Some(id), _) => {
                let (from, to): (Vec<NaiveDate>, Vec<NaiveDate>) = m.owed.iter().filter(|o| o.0 == Some(*id)).map(|o| (o.1.from, o.1.to)).unzip();
                let (Some(first), Some(last)) = (from.first(), to.first()) else { continue };
                // What costs nothing today stays open. It has a price again when the last day of the membership is moved.
                let all: Option<(NaiveDate, NaiveDate)> =
                    sqlx::query_as("SELECT first_day, last_day FROM billing.missed_days WHERE id = $1 AND settled_at IS NULL FOR UPDATE")
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await?;
                let Some(all) = all else { return Err(Error::conflict("Somebody has decided about this month already.")) };
                let done = sqlx::query(
                    "UPDATE billing.missed_days SET first_day = $5, last_day = $6, settled_at = now(), settled_by = $2, how = $3, reason = $4 WHERE id = $1 AND settled_at IS NULL",
                )
                .bind(id)
                .bind(actor)
                .bind(how)
                .bind(why)
                .bind(first)
                .bind(last)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "INSERT INTO billing.missed_days (id, membership_id, addon_id, given_back, extra, club_id, first_day, last_day, found_at, settled_at, settled_by, how, reason)
                     SELECT gen_random_uuid(), d.membership_id, d.addon_id, d.given_back, d.extra, d.club_id, x.first_day, x.last_day, d.found_at, x.settled_at, x.settled_by, x.how, x.reason FROM billing.missed_days d
                       CROSS JOIN LATERAL (SELECT f AS first_day, t AS last_day, d.settled_at, d.settled_by, d.how, d.reason FROM unnest($2::date[], $3::date[]) p(f, t) WHERE f <> d.first_day
                         UNION ALL SELECT lower(r), upper(r) - 1, NULL, NULL, NULL, NULL
                         FROM unnest(datemultirange(daterange($4, $5, '[]')) - (SELECT range_agg(daterange(f, t, '[]')) FROM unnest($2::date[], $3::date[]) p(f, t))) r) x
                     WHERE d.id = $1",
                )
                .bind(id)
                .bind(&from)
                .bind(&to)
                .bind(all.0)
                .bind(all.1)
                .execute(&mut *tx)
                .await?;
                done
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
        if row.is_none() {
            owed::older(tx, o).await?;
        }
    }
    for o in &m.before {
        owed::keep(tx, o, m.club_id).await?;
    }
    // What is left of its months is on the list by itself from here on.
    for k in known(tx, &[m.membership_id]).await? {
        owed::opened(tx, &k).await?;
    }
    if more {
        return Ok(());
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
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The line as it is on a bill by hand. It names its days in words too and has a key that the database takes once.
fn by_hand(mut line: Line, rows: &HashMap<Uuid, Uuid>, n: usize) -> Line {
    let Some((from, to)) = line.period else {
        // The fee on joining is billed without the days here.
        line.days = None;
        return line;
    };
    if let Some(days) = line.days {
        let days_of = format!("{} to {}", from.format("%b %-d, %Y"), to.format("%b %-d, %Y"));
        line.detail = Some(line.detail.map_or(days_of.clone(), |d| format!("{days_of}, {d}")));
        line.once_key = Some(format!("missed:{}:{n}", rows.get(&days).unwrap_or(&days)));
    }
    line
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct BillMonth {
    /// What `listUnbilledMonths` said it comes to. Another amount is refused, so nobody is billed something else than was seen.
    pub amount_minor: i64,
    /// Bill the fee on joining and not the days, as `listUnbilledMonths` said.
    #[serde(default)]
    pub joining_fee: bool,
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
    let (club, m, held, more) = Box::pin(self::held(tx, &caller, id, month, body.joining_fee)).await?;
    same(&club, &m, body.amount_minor)?;
    if m.billed_before {
        return Err(Error::conflict(GIVEN_BACK));
    }
    let actor = caller.actor();
    let owed: Vec<Owed> = m.owed.iter().map(|o| o.1.clone()).collect();
    let rows: HashMap<Uuid, Uuid> = m.owed.iter().filter_map(|(row, o)| Some((o.id, (*row)?))).collect();
    let own = owed.first().map(|o| (o.account_id, o.person_id));
    let due = dues(&owed, &payers(tx, &club, &owed, Before::Bills(&[])).await?, &books(tx, club.id).await?, &Ways::default(), &club);
    let rates = settings::rates(tx, club.id, m.month).await?;
    // The database refuses these days as well, and says it less plainly.
    for account in held.keys() {
        if said_paid::until(tx, *account).await?.is_some() {
            return Err(Error::conflict(SAID_PAID));
        }
    }
    settle(tx, &m, more, "billed", None, &actor).await?;
    let bills: Vec<_> = due.into_iter().map(|((account, _), d)| (account, d.bill(&rates, &club))).filter(|(_, bill)| bill.priced.total() != 0).collect();
    for (account, _) in &bills {
        if !may_charge(tx, *account).await? {
            return Err(Error::conflict(if own.is_some_and(|o| o.0 == *account) { NOT_OURS } else { PART_NOT_OURS }));
        }
        if paid_there(tx, *account).await? {
            return Err(Error::conflict(PAID_THERE));
        }
    }
    for o in &owed {
        owed::record(tx, o, &club, &rates).await?;
    }
    stops::here().await;
    let (mut made, mut n) = (Vec::new(), 0);
    for (account, bill) in bills {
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
    let about = json!({ "club_id": club.id, "month": m.month, "joining_fee": m.joining_fee, "amount_minor": body.amount_minor, "currency": club.currency, "invoices": made });
    audit(tx, &actor, "membership.month_billed", ("membership", id), own.and_then(|o| o.1), None, Some(about)).await?;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
    event(tx, &actor, "membership.month_billed", ("membership", id), version, json!({ "club_id": club.id, "month": m.month, "invoice_ids": made })).await?;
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
    /// Decide about the fee on joining and not the days, as `listUnbilledMonths` said.
    #[serde(default)]
    pub joining_fee: bool,
    /// Why nobody is billed. It is kept in Activity with your name.
    pub reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct MonthLetGo {
    pub membership_id: Uuid,
    pub month: NaiveDate,
    pub amount_minor: i64,
}

/// Decide that nobody is billed for a month. No run bills it afterwards, and it cannot be taken back. Only a person can, and more
/// than the club's limit needs `billing.refund`.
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
    let (club, m, _, more) = Box::pin(held(tx, &caller, id, month, body.joining_fee)).await?;
    same(&club, &m, body.amount_minor)?;
    limit(&caller, &club, body.amount_minor)?;
    let actor = caller.actor();
    settle(tx, &m, more, "let_go", Some(why), &actor).await?;
    let person = m.owed.first().and_then(|o| o.1.person_id);
    let about = json!({ "club_id": club.id, "month": m.month, "joining_fee": m.joining_fee, "amount_minor": body.amount_minor, "currency": club.currency, "reason": why });
    audit(tx, &actor, "membership.month_not_billed", ("membership", id), person, None, Some(about)).await?;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
    event(tx, &actor, "membership.month_not_billed", ("membership", id), version, json!({ "club_id": club.id, "month": m.month })).await?;
    stops::here().await;
    let answer = Answer::new(StatusCode::OK, version, &MonthLetGo { membership_id: id, month: m.month, amount_minor: body.amount_minor })?;
    change.finish(&app, answer).await
}
