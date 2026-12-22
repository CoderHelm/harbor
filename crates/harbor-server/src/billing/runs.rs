//! The billing run: look at a month first, then bill and charge it.
//!
//! A run is a list of payers. Each is billed in one transaction that writes the invoice, the
//! ledger and how far the membership is billed, so stopping anywhere leaves a payer either
//! billed or not. Charging follows, with its own record made before the provider is asked.
//! Starting again goes on with whoever is left.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Months, NaiveDate, Utc};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use harbor_core::tax::part;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::invoices::{self, Line, New, hold};
use super::ledger::PAYER;
use super::owed::{self, Owed, Since, month_of};
use super::payments::{self, Began, NOT_OURS, Want, begin_charge, may_charge, send};
use super::settings::{self, Club, Rates};
use super::{check, debts, harbor, stops};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, event, expected_version};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

/// How many payers are worked on at once.
const AT_ONCE: usize = 8;

/// What one payer is to be billed.
#[derive(Default)]
struct Due {
    lines: Vec<Line>,
    memberships: Vec<Uuid>,
    gap: bool,
    nobody: bool,
    free: bool,
}

impl Due {
    fn net(&self) -> i64 {
        self.lines.iter().map(|l| l.amount_minor).sum()
    }
    fn of(&self, membership: Uuid) -> i64 {
        self.lines.iter().filter(|l| l.membership_id == Some(membership)).map(|l| l.amount_minor).sum()
    }
    fn priced(&self, rates: &Rates, club: &Club) -> invoices::Priced {
        let lines: Vec<(i64, &str)> = self.lines.iter().map(|l| (l.amount_minor, l.tax_category.as_str())).collect();
        invoices::price(&lines, rates, club.settings.prices_include_tax)
    }
}

/// Who pays and with what. A payer whose memberships are paid with two cards gets two bills.
pub(crate) type Key = (Uuid, Option<Uuid>);

/// What each membership is paid with, and what the others who share its cost use.
#[derive(Default)]
struct Ways {
    named: HashMap<Uuid, Option<Uuid>>,
    usual: HashMap<Uuid, Uuid>,
    /// They pay by invoice, so there is nothing to charge.
    invoice: HashSet<Uuid>,
}

impl Ways {
    async fn read(db: &mut PgConnection, club: Uuid, owed: &[&Owed]) -> Result<Self> {
        let ids: Vec<Uuid> = owed.iter().map(|o| o.membership_id).collect::<HashSet<_>>().into_iter().collect();
        let named: Vec<(Uuid, Option<Uuid>)> =
            sqlx::query_as("SELECT m, w.method_id FROM unnest($1::uuid[]) m CROSS JOIN LATERAL billing.pays_with(m) w").bind(&ids).fetch_all(&mut *db).await?;
        let usual: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT p.account_id, p.id FROM billing.payment_method p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1 AND p.is_default AND p.ended_at IS NULL",
        )
        .bind(club)
        .fetch_all(&mut *db)
        .await?;
        let invoice: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM billing.account WHERE club_id = $1 AND collect = 'invoice'").bind(club).fetch_all(db).await?;
        Ok(Self { named: named.into_iter().collect(), usual: usual.into_iter().collect(), invoice: invoice.into_iter().collect() })
    }

    fn of(&self, membership: Uuid, own: Uuid, account: Uuid) -> Key {
        let method = if self.invoice.contains(&account) {
            None
        } else if account == own {
            self.named.get(&membership).copied().flatten()
        } else {
            self.usual.get(&account).copied()
        };
        (account, method)
    }
}

struct Split {
    account_id: Uuid,
    share_ppm: Option<i32>,
    amount_minor: Option<i64>,
}

type Splits = HashMap<Uuid, Vec<Split>>;

async fn splits(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<Splits> {
    let rows: Vec<(Uuid, Uuid, Option<i32>, Option<i64>)> = sqlx::query_as(
        "SELECT s.membership_id, s.account_id, s.share_ppm, s.amount_minor FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id
         WHERE m.club_id = $1 AND s.starts_on <= $2 AND (s.ends_on IS NULL OR s.ends_on >= $2) ORDER BY s.created_at, s.id",
    )
    .bind(club)
    .bind(on)
    .fetch_all(db)
    .await?;
    let mut out = Splits::new();
    for (membership, account_id, share_ppm, amount_minor) in rows {
        out.entry(membership).or_default().push(Split { account_id, share_ppm, amount_minor });
    }
    Ok(out)
}

/// Who pays how much of an amount. The parts always come to the amount.
fn share(amount: i64, own: Uuid, splits: &[Split]) -> Vec<(Uuid, i64)> {
    let mut left = amount;
    let mut out = Vec::new();
    for s in splits {
        let wanted = s.amount_minor.unwrap_or_else(|| part(amount, i64::from(s.share_ppm.unwrap_or(0)), 1_000_000));
        let paid = wanted.clamp(0, left.max(0));
        left -= paid;
        out.push((s.account_id, paid));
    }
    out.push((own, left));
    out
}

fn percent(ppm: i64) -> String {
    let text = format!("{:.4}", ppm as f64 / 10_000.0);
    format!("{}%", text.trim_end_matches('0').trim_end_matches('.'))
}

fn days(o: &Owed) -> Option<String> {
    (o.cadence == "monthly" && o.days != o.of_days).then(|| match o.frozen_days {
        0 => format!("{} of {} days", o.days, o.of_days),
        n => format!("{} of {} days, frozen for {n}", o.days, o.of_days),
    })
}

/// How income is booked and taxed, by plan.
type Books = HashMap<Uuid, (String, String)>;

async fn books(db: &mut PgConnection, club: Uuid) -> Result<Books> {
    let rows: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT plan_id, ledger_code, tax_category FROM billing.accounting_map WHERE club_id = $1").bind(club).fetch_all(db).await?;
    Ok(rows.into_iter().map(|(plan, code, tax)| (plan, (code, tax))).collect())
}

fn dues(owed: &[Owed], splits: &Splits, books: &Books, ways: &Ways, club: &Club) -> BTreeMap<Key, Due> {
    let mut out: BTreeMap<Key, Due> = BTreeMap::new();
    for o in owed {
        let (ledger_code, tax_category) =
            books.get(&o.plan_id).cloned().unwrap_or_else(|| (club.settings.default_ledger_code.clone(), club.settings.default_tax.clone()));
        let line = |description: String, detail: Option<String>, amount_minor: i64, key: String| Line {
            description,
            detail,
            amount_minor,
            tax_category: tax_category.clone(),
            ledger_code: ledger_code.clone(),
            membership_id: Some(o.membership_id),
            plan_id: Some(o.plan_id),
            person_id: o.person_id,
            period: Some((o.from, o.to)),
            once_key: Some(format!("{}:{}:{key}", o.membership_id, o.from)),
        };
        let mut give = |account: Uuid, lines: Vec<Line>| {
            let due = out.entry(ways.of(o.membership_id, o.account_id, account)).or_default();
            due.lines.extend(lines);
            if !due.memberships.contains(&o.membership_id) {
                due.memberships.push(o.membership_id);
            }
            due.gap |= o.gap;
            due.nobody |= o.person_id.is_none();
            due.free |= o.parts.iter().map(|p| p.full_minor).sum::<i64>() == 0;
        };
        let amount = o.amount();
        match splits.get(&o.membership_id).filter(|_| amount > 0) {
            None => {
                let lines = o.parts.iter().filter(|p| p.amount_minor != 0).map(|p| {
                    let name = match (p.reason.as_str(), &p.note) {
                        ("list_price" | "imported", _) => o.plan.clone(),
                        (_, Some(note)) => format!("{}, {note}", o.plan),
                        ("promotion", None) => format!("{}, promotion", o.plan),
                        ("complimentary", None) => format!("{}, free of charge", o.plan),
                        _ => format!("{}, price set by staff", o.plan),
                    };
                    line(name, days(o), p.amount_minor, p.price_line.to_string())
                });
                give(o.account_id, lines.collect());
            }
            Some(splits) => {
                for (account, minor) in share(amount, o.account_id, splits) {
                    let whole = format!("{} of {}", percent(part(minor, 1_000_000, amount)), harbor_core::money::format(amount, &o.currency));
                    let detail = days(o).map_or(whole.clone(), |d| format!("{whole}, {d}"));
                    let lines = if minor == 0 { Vec::new() } else { vec![line(o.plan.clone(), Some(detail), minor, account.to_string())] };
                    give(account, lines);
                }
            }
        }
    }
    out
}

/// Why a payer's bill is not what it was last month.
#[derive(Serialize, Deserialize, Clone, ToSchema)]
pub struct BillChange {
    /// `started`, `ended`, `frozen`, `back`, `price`, `part_month`, `yearly`, `once`, `caught_up`, `billed` or `shared`.
    pub kind: String,
    pub membership_id: Uuid,
    pub plan: String,
    pub person: Option<String>,
    pub amount_minor: i64,
}

/// `later` says that the membership goes on, so having nothing to bill means it was billed before.
fn why(now: &[&Owed], before: Option<&Owed>, later: bool, amount: i64, was: i64) -> &'static str {
    let last = now.last().copied();
    match last.or(before).map_or("monthly", |o| o.cadence.as_str()) {
        "yearly" => return "yearly",
        "once" => return "once",
        _ => {}
    }
    match (last, before) {
        (None, _) if later => "billed",
        (None, _) => "ended",
        (Some(_), None) if now.len() > 1 => "caught_up",
        (Some(_), None) => "started",
        _ if now.len() > 1 => "caught_up",
        (Some(n), Some(b)) if n.frozen_days > b.frozen_days => "frozen",
        (Some(n), Some(b)) if n.frozen_days < b.frozen_days => "back",
        (Some(n), Some(b)) if n.of_days - n.days != b.of_days - b.days => {
            if amount < was {
                "ended"
            } else {
                "part_month"
            }
        }
        (Some(n), Some(b)) if n.amount() == b.amount() => "shared",
        _ => "price",
    }
}

#[derive(Serialize)]
pub(crate) struct Item {
    id: Uuid,
    pub(crate) account_id: Uuid,
    pub(crate) method_id: Option<Uuid>,
    group_no: i32,
    memberships: Vec<Uuid>,
    net_minor: i64,
    tax_minor: i64,
    total_minor: i64,
    previous_minor: i64,
    currency: String,
    how: String,
    pub(crate) lines: Value,
    changes: Vec<BillChange>,
    odd: Vec<&'static str>,
}

#[derive(FromRow)]
struct Paying {
    id: Uuid,
    method_id: Option<Uuid>,
    currency: String,
    how: String,
    expired: bool,
    owes: bool,
}

/// Works out a month for every payer of a club.
pub(crate) async fn work_out(db: &mut PgConnection, club: &Club, month: NaiveDate, compare: bool) -> Result<Vec<Item>> {
    let prorate = club.settings.prorate;
    let last_month = month - Months::new(1);
    // A comparison is about the month itself, whatever Harbor has billed.
    let since = if compare { Since::Never } else { Since::LastBilled };
    let now = owed::owed(db, club.id, month, prorate, since, None).await?;
    let nominal = owed::owed(db, club.id, month, prorate, Since::Never, None).await?;
    let before = owed::owed(db, club.id, last_month, prorate, Since::Never, None).await?;
    let books = books(db, club.id).await?;
    let (split_now, split_before) = (splits(db, club.id, month).await?, splits(db, club.id, last_month).await?);
    let rates = settings::rates(db, club.id, month).await?;
    let ways = Ways::read(db, club.id, &now.iter().chain(&before).collect::<Vec<_>>()).await?;
    let due = dues(&now, &split_now, &books, &ways, club);
    let was = dues(&before, &split_before, &books, &ways, club);

    let mut now_by: HashMap<Uuid, Vec<&Owed>> = HashMap::new();
    for o in &now {
        now_by.entry(o.membership_id).or_default().push(o);
    }
    let before_by: HashMap<Uuid, &Owed> = before.iter().map(|o| (o.membership_id, o)).collect();
    let going_on: HashSet<Uuid> = nominal.iter().map(|o| o.membership_id).collect();

    let keys: Vec<Key> = due.keys().chain(was.keys()).copied().collect::<HashSet<_>>().into_iter().collect();
    let paying: Vec<Paying> = sqlx::query_as(
        "SELECT a.id, m.id AS method_id, a.currency::text AS currency, CASE WHEN a.collect = 'invoice' THEN 'invoice' ELSE coalesce(m.kind, 'none') END AS how, coalesce(m.expires_on < $2, false) AS expired,
           EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id AND state = 'open') AS owes
         FROM unnest($1::uuid[], $3::uuid[]) k(account, method) JOIN billing.account a ON a.id = k.account LEFT JOIN billing.payment_method m ON m.id = k.method ORDER BY a.id, m.id",
    )
    .bind(keys.iter().map(|k| k.0).collect::<Vec<_>>())
    .bind(club.today)
    .bind(keys.iter().map(|k| k.1).collect::<Vec<_>>())
    .fetch_all(db)
    .await?;

    let groups = groups(&due);
    let nothing = Due::default();
    let mut items = Vec::new();
    for p in paying {
        // Whoever had a bill last month and has none now is listed too, as a change.
        let key = (p.id, p.method_id);
        let (d, w) = (due.get(&key).unwrap_or(&nothing), was.get(&key).unwrap_or(&nothing));
        let priced = d.priced(&rates, club);
        let mut changes = Vec::new();
        for m in d.memberships.iter().chain(w.memberships.iter().filter(|m| !d.memberships.contains(m))) {
            let (amount, was) = (d.of(*m), w.of(*m));
            let (n, b) = (now_by.get(m).map(Vec::as_slice).unwrap_or_default(), before_by.get(m).copied());
            let Some(about) = n.last().copied().or(b).filter(|_| amount != was) else { continue };
            changes.push(BillChange {
                kind: why(n, b, going_on.contains(m), amount, was).into(),
                membership_id: *m,
                plan: about.plan.clone(),
                person: about.person.clone(),
                amount_minor: amount - was,
            });
        }
        if d.memberships.is_empty() && changes.is_empty() {
            continue;
        }
        let bills = priced.total() > 0;
        let odd = [
            ("no_method", bills && p.how == "none"),
            ("expired", bills && p.expired && p.how != "invoice"),
            ("owes", bills && p.owes),
            ("gap", d.gap),
            ("nobody", d.nobody),
            ("free", d.free),
            ("below_zero", priced.net < 0),
        ];
        let lines = d.lines.iter().zip(&priced.lines).map(|(l, (net, tax))| {
            json!({ "description": l.description, "detail": l.detail, "net_minor": net, "tax_minor": tax, "membership_id": l.membership_id, "person_id": l.person_id,
                "from": l.period.map(|p| p.0), "to": l.period.map(|p| p.1) })
        });
        items.push(Item {
            id: Uuid::now_v7(),
            account_id: p.id,
            method_id: p.method_id,
            group_no: groups.get(&key).copied().unwrap_or(0),
            memberships: d.memberships.clone(),
            net_minor: priced.net,
            tax_minor: priced.tax,
            total_minor: priced.total(),
            previous_minor: w.net(),
            currency: p.currency,
            how: p.how,
            lines: lines.collect(),
            changes,
            odd: odd.into_iter().filter(|o| o.1).map(|o| o.0).collect(),
        });
    }
    // Far above what the others pay, which is often a slip of the keyboard.
    let mut nets: Vec<i64> = items.iter().map(|i| i.net_minor).filter(|n| *n > 0).collect();
    nets.sort_unstable();
    if let Some(middle) = nets.get(nets.len() / 2).copied().filter(|_| nets.len() >= 10) {
        let large = |i: &&mut Item| i.net_minor > middle * 10 && i.previous_minor * 2 < i.net_minor && !i.changes.iter().any(|c| c.kind == "yearly");
        for i in items.iter_mut().filter(large) {
            i.odd.push("large");
        }
    }
    Ok(items)
}

/// Payers who share a membership get the same number, since they are billed together.
fn groups(due: &BTreeMap<Key, Due>) -> HashMap<Key, i32> {
    let mut of: HashMap<Key, i32> = HashMap::new();
    let mut by_membership: HashMap<Uuid, i32> = HashMap::new();
    let mut next = 0;
    for (key, d) in due {
        let met: HashSet<i32> = d.memberships.iter().filter_map(|m| by_membership.get(m).copied()).collect();
        let number = met.iter().copied().min().unwrap_or_else(|| {
            next += 1;
            next
        });
        if met.len() > 1 {
            for n in of.values_mut().chain(by_membership.values_mut()).filter(|n| met.contains(n)) {
                *n = number;
            }
        }
        of.insert(*key, number);
        by_membership.extend(d.memberships.iter().map(|m| (*m, number)));
    }
    of
}

/// Fills in a run that was asked for. Doing it twice changes nothing.
pub async fn preview(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let row: Option<(Uuid, NaiveDate, String)> =
        sqlx::query_as("SELECT club_id, period_start, kind FROM billing.run WHERE id = $1 AND state = 'previewing' FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((club, month, kind)) = row else { return Ok(()) };
    let club = settings::club(&mut tx, club).await?;
    let items = match work_out(&mut tx, &club, month, kind == "compare").await {
        Ok(items) => items,
        Err(e) => {
            tx.rollback().await?;
            sqlx::query("UPDATE billing.run SET state = 'failed', failure = 'The month could not be worked out. Nothing was billed.', updated_at = now(), version = version + 1 WHERE id = $1 AND state = 'previewing'")
                .bind(id)
                .execute(&app.pool)
                .await?;
            return Err(e);
        }
    };
    for some in items.chunks(1000) {
        sqlx::query(
            "INSERT INTO billing.run_item (id, run_id, account_id, method_id, group_no, memberships, net_minor, tax_minor, total_minor, previous_minor, currency, how, lines, changes, odd)
             SELECT id, $1, account_id, method_id, group_no, ARRAY(SELECT jsonb_array_elements_text(memberships)::uuid), net_minor, tax_minor, total_minor, previous_minor, currency, how, lines, changes,
               ARRAY(SELECT jsonb_array_elements_text(odd))
             FROM jsonb_to_recordset($2) AS x(id uuid, account_id uuid, method_id uuid, group_no int, memberships jsonb, net_minor bigint, tax_minor bigint, total_minor bigint, previous_minor bigint, currency text,
               how text, lines jsonb, changes jsonb, odd jsonb)",
        )
        .bind(id)
        .bind(serde_json::to_value(some)?)
        .execute(&mut *tx)
        .await?;
        stops::here().await;
    }
    sqlx::query("UPDATE billing.run SET state = 'ready', previewed_at = now(), updated_at = now(), version = version + 1 WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    stops::here().await;
    tx.commit().await?;
    Ok(())
}

/// Bills and charges whoever is left in a run. False when time ran out before the end.
pub async fn bill(app: &App, id: Uuid, deadline: Option<Instant>) -> Result<bool> {
    let row: Option<(Uuid, NaiveDate, Value)> = sqlx::query_as("SELECT club_id, period_start, started_by FROM billing.run WHERE id = $1 AND state = 'running'")
        .bind(id)
        .fetch_optional(&app.pool)
        .await?;
    let Some((club, month, actor)) = row else { return Ok(true) };
    let club = {
        let mut db = app.pool.acquire().await?;
        settings::club(&mut db, club).await?
    };
    // Any charge that was saved before a stop, and never asked for or never heard back.
    payments::loose_ends(app, club.id, Some(id)).await?;
    let run = Run { app, id, club: &club, month, actor: &actor, deadline };
    loop {
        // One that was billed and not charged is on its own. The others go by group.
        let work: Vec<(i32, Option<Uuid>)> = sqlx::query_as(
            "SELECT DISTINCT group_no, CASE WHEN state = 'invoiced' THEN id END FROM billing.run_item WHERE run_id = $1 AND state IN ('new', 'invoiced')
               AND (first OR NOT (SELECT first_only FROM billing.run WHERE id = $1)) ORDER BY 1 LIMIT 200",
        )
        .bind(id)
        .fetch_all(&app.pool)
        .await?;
        if work.is_empty() {
            break;
        }
        let mut todo = work.into_iter();
        let mut doing: FuturesUnordered<_> = todo.by_ref().take(AT_ONCE).map(|(group, invoiced)| run.one(group, invoiced)).collect();
        let mut end = None;
        while let Some(went) = doing.next().await {
            if !matches!(went, Ok(Went::On)) {
                // Nobody new is begun, and the ones being charged are heard out.
                end.get_or_insert(went);
            } else if let (None, Some((group, invoiced))) = (&end, todo.next()) {
                doing.push(run.one(group, invoiced));
            }
        }
        match end {
            None | Some(Ok(Went::On)) => {}
            Some(Ok(Went::Paused)) => return Ok(true),
            Some(Ok(Went::Late)) => return Ok(false),
            Some(Err(e)) => return Err(e),
        }
    }
    if !first_done(app, id).await? {
        close(app, id).await?;
    }
    Ok(true)
}

/// Pauses a run once its first group is billed and others are left.
async fn first_done(app: &App, id: Uuid) -> Result<bool> {
    let mut tx = app.pool.begin().await?;
    let paused: Option<i32> = sqlx::query_scalar(
        "UPDATE billing.run SET state = 'paused', first_only = false, updated_at = now(), version = version + 1 WHERE id = $1 AND state = 'running' AND first_only
           AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = $1 AND state = 'new' AND NOT first) RETURNING version",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(version) = paused {
        event(&mut tx, &harbor(), "billing_run.first_done", ("billing_run", id), version, json!({})).await?;
    }
    stops::here().await;
    tx.commit().await?;
    Ok(paused.is_some())
}

/// Ends a run once nobody in it is waiting to be billed or asked.
async fn close(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let done: Option<i32> = sqlx::query_scalar(
        "UPDATE billing.run SET state = 'done', finished_at = now(), updated_at = now(), version = version + 1 WHERE id = $1 AND state = 'running'
           AND NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = $1 AND state IN ('new', 'invoiced', 'charging')) RETURNING version",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(version) = done {
        let left = check::check(&mut tx, id).await?.listed.len() as i32;
        sqlx::query("UPDATE billing.run SET left_over = $2 WHERE id = $1").bind(id).bind(left).execute(&mut *tx).await?;
        event(&mut tx, &harbor(), "billing_run.finished", ("billing_run", id), version, json!({})).await?;
    }
    stops::here().await;
    tx.commit().await?;
    Ok(())
}

/// Ends the run a payment was in, when that was the last one waiting.
pub async fn close_for(app: &App, payment: Uuid) -> Result<()> {
    let run: Option<Uuid> = sqlx::query_scalar(
        "SELECT r.id FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id JOIN billing.run r ON r.id = i.run_id WHERE p.id = $1 AND r.state = 'running'
           AND NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state IN ('new', 'invoiced', 'charging'))",
    )
    .bind(payment)
    .fetch_optional(&app.pool)
    .await?;
    if let Some(run) = run { close(app, run).await } else { Ok(()) }
}

/// Picks up runs that were cut off, such as by a restart.
pub async fn carry_on(app: &App) -> Result<()> {
    let open: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, state FROM billing.run WHERE state IN ('previewing', 'running')").fetch_all(&app.pool).await?;
    for (id, state) in open {
        app.start(if state == "running" { Job::Bill(id) } else { Job::Preview(id) }).await?;
    }
    Ok(())
}

enum Went {
    On,
    Paused,
    Late,
}

struct Run<'a> {
    app: &'a App,
    id: Uuid,
    club: &'a Club,
    month: NaiveDate,
    actor: &'a Value,
    deadline: Option<Instant>,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    account_id: Uuid,
    method_id: Option<Uuid>,
    memberships: Vec<Uuid>,
    net_minor: i64,
    tax_minor: i64,
    how: String,
}

impl Run<'_> {
    async fn one(&self, group: i32, invoiced: Option<Uuid>) -> Result<Went> {
        if self.deadline.is_some_and(|d| Instant::now() > d) {
            return Ok(Went::Late);
        }
        let items = match invoiced {
            Some(item) => {
                let state: String = sqlx::query_scalar("SELECT state FROM billing.run WHERE id = $1").bind(self.id).fetch_one(&self.app.pool).await?;
                if state != "running" {
                    return Ok(Went::Paused);
                }
                vec![item]
            }
            None => match self.invoice(group).await? {
                Some(items) => items,
                None => return Ok(Went::Paused),
            },
        };
        for item in items {
            self.charge(item).await?;
        }
        Ok(Went::On)
    }

    /// Sets a group aside with the reason.
    async fn aside(&self, tx: &mut PgConnection, items: &[Row], state: &str, note: &str) -> Result<()> {
        let ids: Vec<Uuid> = items.iter().map(|i| i.id).collect();
        sqlx::query("UPDATE billing.run_item SET state = $2, note = $3, updated_at = now() WHERE id = ANY($1)")
            .bind(ids)
            .bind(state)
            .bind(note)
            .execute(tx)
            .await?;
        Ok(())
    }

    /// Bills everyone in a group in one transaction. None when the run was paused.
    async fn invoice(&self, group: i32) -> Result<Option<Vec<Uuid>>> {
        let mut tx = self.app.pool.begin().await?;
        // Held shared, so a pause waits for the payers being worked on and stops before the next.
        let state: String = sqlx::query_scalar("SELECT state FROM billing.run WHERE id = $1 FOR SHARE").bind(self.id).fetch_one(&mut *tx).await?;
        if state != "running" {
            return Ok(None);
        }
        // Another worker may have this group, and then waiting here finds nothing left of it.
        let items: Vec<Row> = sqlx::query_as(
            "SELECT id, account_id, method_id, memberships, net_minor, tax_minor, how FROM billing.run_item WHERE run_id = $1 AND group_no = $2 AND state = 'new' ORDER BY account_id FOR UPDATE",
        )
        .bind(self.id)
        .bind(group)
        .fetch_all(&mut *tx)
        .await?;
        if items.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let mut payers = HashMap::new();
        for i in &items {
            payers.insert(i.account_id, hold(&mut tx, i.account_id).await?);
        }
        for account in payers.keys() {
            if !may_charge(&mut tx, *account).await? {
                self.aside(&mut tx, &items, "held", NOT_OURS).await?;
                tx.commit().await?;
                return Ok(Some(Vec::new()));
            }
        }
        let memberships: Vec<Uuid> = items.iter().flat_map(|i| i.memberships.iter().copied()).collect::<HashSet<_>>().into_iter().collect();
        sqlx::query("SELECT id FROM memberships.membership WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&memberships).execute(&mut *tx).await?;
        let club = self.club;
        let owed = owed::owed(&mut tx, club.id, self.month, club.settings.prorate, Since::LastBilled, Some(&memberships)).await?;
        let ways = Ways::read(&mut tx, club.id, &owed.iter().collect::<Vec<_>>()).await?;
        let mut due = dues(&owed, &splits(&mut tx, club.id, self.month).await?, &books(&mut tx, club.id).await?, &ways, club);
        let rates = settings::rates(&mut tx, club.id, self.month).await?;
        let as_seen = |i: &Row| {
            let p = due.get(&(i.account_id, i.method_id)).map(|d| d.priced(&rates, club)).unwrap_or_default();
            p.net == i.net_minor && p.tax == i.tax_minor
        };
        if !items.iter().all(as_seen) || due.keys().any(|k| !items.iter().any(|i| (i.account_id, i.method_id) == *k)) {
            // Only what somebody looked at is billed. This one waits for the next preview.
            let (state, note) = if owed.is_empty() {
                ("gone", "Nothing is owed for this month any more.")
            } else {
                ("held", "This changed after the preview, so it was not billed.")
            };
            self.aside(&mut tx, &items, state, note).await?;
            tx.commit().await?;
            return Ok(Some(Vec::new()));
        }
        if items.iter().any(|i| i.net_minor < 0) {
            self.aside(&mut tx, &items, "held", "This comes to less than zero. Look at the prices.").await?;
            tx.commit().await?;
            return Ok(Some(Vec::new()));
        }
        for o in &owed {
            owed::billed(&mut tx, o).await?;
        }
        stops::here().await;
        let mut out = Vec::new();
        for i in &items {
            let lines = due.remove(&(i.account_id, i.method_id)).unwrap_or_default().lines;
            let (state, invoice, note) = if i.net_minor + i.tax_minor == 0 {
                ("nothing", None, None)
            } else {
                let (from, to) = (lines.iter().filter_map(|l| l.period).map(|p| p.0).min(), lines.iter().filter_map(|l| l.period).map(|p| p.1).max());
                let new = New { lines, due_on: None, period: from.zip(to), run_id: Some(self.id), taxed_on: self.month, actor: self.actor };
                let made = invoices::issue(&mut tx, club, &payers[&i.account_id], new).await?;
                match (made.open, i.how.as_str()) {
                    (0, _) => ("paid", Some(made.id), Some("Paid from credit.")),
                    (_, "invoice") => ("billed", Some(made.id), None),
                    _ => ("invoiced", Some(made.id), None),
                }
            };
            sqlx::query("UPDATE billing.run_item SET state = $2, invoice_id = $3, note = $4, updated_at = now() WHERE id = $1")
                .bind(i.id)
                .bind(state)
                .bind(invoice)
                .bind(note)
                .execute(&mut *tx)
                .await?;
            stops::here().await;
            if state == "invoiced" {
                out.push(i.id);
            }
        }
        tx.commit().await?;
        stops::here().await;
        Ok(Some(out))
    }

    /// Charges one payer for the invoice the run made.
    async fn charge(&self, item: Uuid) -> Result<()> {
        let mut tx = self.app.pool.begin().await?;
        let account: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.run_item WHERE id = $1").bind(item).fetch_one(&mut *tx).await?;
        let payer = hold(&mut tx, account).await?;
        let row: Option<(Uuid, Option<Uuid>)> =
            sqlx::query_as("SELECT invoice_id, method_id FROM billing.run_item WHERE id = $1 AND state = 'invoiced' FOR UPDATE")
                .bind(item)
                .fetch_optional(&mut *tx)
                .await?;
        let Some((invoice, method)) = row else { return Ok(()) };
        let open: i64 = sqlx::query_scalar("SELECT open_minor FROM billing.invoice_standing WHERE id = $1").bind(invoice).fetch_one(&mut *tx).await?;
        let actor = harbor();
        let mut ask = None;
        let (state, note) = if open == 0 {
            ("paid", None)
        } else {
            match begin_charge(&mut tx, &payer, Want { amount: open, invoice: Some(invoice), run_item: Some(item), cause: "run", method, actor: &actor })
                .await?
            {
                Began::Asked(_, a) => {
                    ask = Some(a);
                    ("charging", None)
                }
                Began::No(why) => {
                    debts::open(&mut tx, self.club, account).await?;
                    ("declined", Some(why))
                }
            }
        };
        sqlx::query("UPDATE billing.run_item SET state = $2, note = $3, updated_at = now() WHERE id = $1")
            .bind(item)
            .bind(state)
            .bind(note)
            .execute(&mut *tx)
            .await?;
        stops::here().await;
        tx.commit().await?;
        stops::here().await;
        if let Some(ask) = ask {
            send(self.app, *ask).await?;
        }
        Ok(())
    }
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct RunRow {
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    /// `bill`, or `compare` for one that is only ever computed.
    pub kind: String,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    /// `previewing`, `ready`, `running`, `paused`, `done`, `dropped` or `failed`.
    pub state: String,
    pub failure: Option<String>,
    pub currency: String,
    pub total_minor: i64,
    pub payers: i64,
    /// Somebody else has to approve it before it can start.
    pub needs_approval: bool,
    pub approved_by: Option<String>,
    pub started_by: Option<String>,
    /// It is billing the first group, and pauses after them.
    pub first_only: bool,
    /// How many memberships were neither billed nor excused when it ended. `checkBillingRun` lists them.
    pub left_over: Option<i32>,
    pub previewed_at: Option<DateTime<Utc>>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub version: i32,
}

const ROWS: &str = "SELECT r.id, r.club_id, c.name AS club, r.kind, r.period_start, r.period_end, r.state, r.failure, c.currency::text AS currency,
    coalesce(t.total, 0)::bigint AS total_minor, coalesce(t.payers, 0) AS payers, r.needs_approval, r.approved_by ->> 'name' AS approved_by, r.started_by ->> 'name' AS started_by, r.first_only, r.left_over, r.previewed_at, r.started_at, r.finished_at, r.created_at, r.version
  FROM billing.run r JOIN platform.club c ON c.id = r.club_id
  LEFT JOIN LATERAL (SELECT sum(total_minor) AS total, count(*) FILTER (WHERE total_minor > 0) AS payers FROM billing.run_item WHERE run_id = r.id) t ON true";

/// How many payers there are of a kind, and what they come to.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Tally {
    pub key: String,
    pub count: i64,
    pub amount_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct BillingRun {
    #[serde(flatten)]
    pub row: RunRow,
    pub net_minor: i64,
    pub tax_minor: i64,
    /// What the same payers owed last month, without tax.
    pub previous_minor: i64,
    pub by_state: Vec<Tally>,
    /// How it will be collected: `card`, `bank`, `invoice` or `none`.
    pub by_how: Vec<Tally>,
    /// Why it is not what it was last month. These come to the whole difference without tax.
    pub by_change: Vec<Tally>,
    pub odd: Vec<Tally>,
    /// By the words on the lines, without tax.
    pub by_line: Vec<Tally>,
}

pub async fn one(db: &mut PgConnection, id: Uuid) -> Result<BillingRun> {
    let sql = format!("{ROWS} WHERE r.id = $1");
    let row: RunRow = sqlx::query_as(fixed(sql)).bind(id).fetch_optional(&mut *db).await?.ok_or_else(|| Error::not_found("billing run"))?;
    let (net_minor, tax_minor, previous_minor): (i64, i64, i64) = sqlx::query_as(
        "SELECT coalesce(sum(net_minor), 0)::bigint, coalesce(sum(tax_minor), 0)::bigint, coalesce(sum(previous_minor), 0)::bigint FROM billing.run_item WHERE run_id = $1",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    let mut tallies = Vec::new();
    for sql in [
        "SELECT state AS key, count(*), sum(total_minor)::bigint AS amount_minor FROM billing.run_item WHERE run_id = $1 GROUP BY 1 ORDER BY 1",
        "SELECT how AS key, count(*), sum(total_minor)::bigint AS amount_minor FROM billing.run_item WHERE run_id = $1 AND total_minor > 0 GROUP BY 1 ORDER BY 3 DESC",
        "SELECT x ->> 'kind' AS key, count(*), sum((x ->> 'amount_minor')::bigint)::bigint AS amount_minor FROM billing.run_item, jsonb_array_elements(changes) x WHERE run_id = $1
         GROUP BY 1 ORDER BY abs(sum((x ->> 'amount_minor')::bigint)) DESC",
        "SELECT x AS key, count(*), sum(total_minor)::bigint AS amount_minor FROM billing.run_item, unnest(odd) x WHERE run_id = $1 GROUP BY 1 ORDER BY 2 DESC, 1",
        "SELECT x ->> 'description' AS key, count(*), sum((x ->> 'net_minor')::bigint)::bigint AS amount_minor FROM billing.run_item, jsonb_array_elements(lines) x WHERE run_id = $1
         GROUP BY 1 ORDER BY 3 DESC, 1",
    ] {
        tallies.push(sqlx::query_as::<_, Tally>(sql).bind(id).fetch_all(&mut *db).await?);
    }
    let mut next = tallies.into_iter();
    let mut take = || next.next().unwrap_or_default();
    Ok(BillingRun { row, net_minor, tax_minor, previous_minor, by_state: take(), by_how: take(), by_change: take(), odd: take(), by_line: take() })
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RunFind {
    pub club_id: Option<Uuid>,
    /// `bill` or `compare`.
    pub kind: Option<String>,
}

/// Billing runs, newest first.
#[utoipa::path(get, path = "/v1/billing/runs", operation_id = "listBillingRuns", tag = "Billing", params(RunFind), responses((status = 200, body = [RunRow])))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<RunFind>) -> Result<Json<Vec<RunRow>>> {
    let clubs = caller.clubs("billing.read")?;
    let sql = format!(
        "{ROWS} WHERE ($1::uuid[] IS NULL OR r.club_id = ANY($1)) AND ($2::uuid IS NULL OR r.club_id = $2) AND ($3::text IS NULL OR r.kind = $3) AND r.state <> 'dropped' ORDER BY r.created_at DESC LIMIT 60"
    );
    Ok(Json(sqlx::query_as(fixed(sql)).bind(clubs).bind(q.club_id).bind(q.kind).fetch_all(&app.pool).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRun {
    pub club_id: Uuid,
    /// Any day of the month to bill.
    pub month: NaiveDate,
    /// Only compute it, to hold against another system's file. It can never be started.
    #[serde(default)]
    pub compare: bool,
    /// Hold it until somebody else approves it, also when the club does not always ask for that.
    #[serde(default)]
    pub needs_approval: bool,
}

/// Work out a month without billing anyone. A preview nobody started is dropped for the new one.
#[utoipa::path(post, path = "/v1/billing/runs", operation_id = "previewBillingRun", tag = "Billing", request_body = NewRun,
    responses((status = 202, body = BillingRun), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewRun>) -> Result<Answer> {
    caller.need_at("billing.write", body.club_id)?;
    let mut change = begin!(app, caller, headers, body, "POST /v1/billing/runs");
    let tx = &mut change.tx;
    let club = settings::club(tx, body.club_id).await?;
    let (first, last) = month_of(body.month);
    let this = month_of(club.today).0;
    if first > this + Months::new(1) || first < this - Months::new(if body.compare { 12 } else { 1 }) {
        return Err(Error::invalid("month", "Choose this month, the one before or the next one."));
    }
    let actor = caller.actor();
    if !body.compare {
        // Two people asking at once take turns here.
        sqlx::query("SELECT club_id FROM billing.club_settings WHERE club_id = $1 FOR UPDATE").bind(club.id).execute(&mut **tx).await?;
        let live: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT id, state FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state IN ('previewing', 'ready', 'running', 'paused') FOR UPDATE",
        )
        .bind(club.id)
        .fetch_optional(&mut **tx)
        .await?;
        match live {
            Some((_, state)) if state == "running" || state == "paused" => {
                return Err(Error::conflict("A run has started and is not finished. Finish it before looking at another month."));
            }
            Some((old, _)) => {
                sqlx::query("UPDATE billing.run SET state = 'dropped', updated_at = now(), version = version + 1 WHERE id = $1")
                    .bind(old)
                    .execute(&mut **tx)
                    .await?;
            }
            None => {}
        }
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.run (id, club_id, kind, period_start, period_end, created_by, needs_approval) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(id)
        .bind(club.id)
        .bind(if body.compare { "compare" } else { "bill" })
        .bind(first)
        .bind(last)
        .bind(&actor)
        .bind(!body.compare && (body.needs_approval || club.settings.approve_runs))
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "billing_run.previewed", ("billing_run", id), None, None, Some(json!({ "month": first }))).await?;
    let run = one(tx, id).await?;
    let answer = Answer::new(StatusCode::ACCEPTED, run.row.version, &run)?;
    let answer = change.finish(&app, answer).await?;
    app.start(Job::Preview(id)).await?;
    Ok(answer)
}

/// One run, with its totals and what they are made of.
#[utoipa::path(get, path = "/v1/billing/runs/{id}", operation_id = "readBillingRun", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = BillingRun), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<BillingRun>> {
    caller.need("billing.read")?;
    let mut db = app.pool.acquire().await?;
    let run = one(&mut db, id).await?;
    caller.need_at("billing.read", run.row.club_id)?;
    Ok(Json(run))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ItemFind {
    /// A state, as in `by_state`.
    pub state: Option<String>,
    /// How it is collected, as in `by_how`.
    pub how: Option<String>,
    /// A kind of change, as in `by_change`. `none` for the ones that did not change.
    pub change: Option<String>,
    /// Something odd, as in `odd`. `any` for all of them.
    pub odd: Option<String>,
    /// Words on a line, as in `by_line`.
    pub line: Option<String>,
    pub search: Option<String>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct RunItem {
    pub id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub state: String,
    pub net_minor: i64,
    pub tax_minor: i64,
    pub total_minor: i64,
    pub previous_minor: i64,
    pub currency: String,
    pub how: String,
    pub method: Option<String>,
    #[sqlx(json)]
    pub lines: Vec<RunLine>,
    #[sqlx(json)]
    pub changes: Vec<BillChange>,
    pub odd: Vec<String>,
    pub invoice_id: Option<Uuid>,
    pub invoice: Option<String>,
    pub payment_id: Option<Uuid>,
    pub note: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RunLine {
    pub description: String,
    /// How the amount came about.
    pub detail: Option<String>,
    pub net_minor: i64,
    pub tax_minor: i64,
    pub membership_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct ItemPage {
    pub items: Vec<RunItem>,
    pub count: i64,
    pub total_minor: i64,
}

/// The payers in a run.
#[utoipa::path(get, path = "/v1/billing/runs/{id}/items", operation_id = "listBillingRunItems", tag = "Billing", params(("id" = Uuid, Path), ItemFind), responses((status = 200, body = ItemPage)))]
pub async fn items(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ItemFind>) -> Result<Json<ItemPage>> {
    caller.need("billing.read")?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    caller.need_at("billing.read", club.ok_or_else(|| Error::not_found("billing run"))?)?;
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let filter = format!(
        "FROM billing.run_item i JOIN billing.account a ON a.id = i.account_id WHERE i.run_id = $1 AND ($2::text IS NULL OR i.state = $2) AND ($3::text IS NULL OR (i.how = $3 AND i.total_minor > 0))
         AND ($4::text IS NULL OR i.changes @> jsonb_build_array(jsonb_build_object('kind', $4)) OR ($4 = 'none' AND i.changes = '[]')) AND ($5::text IS NULL OR $5 = ANY(i.odd) OR ($5 = 'any' AND i.odd <> '{{}}'))
         AND ($6::text IS NULL OR i.lines @> jsonb_build_array(jsonb_build_object('description', $6))) AND ($7::text IS NULL OR lower({PAYER}) LIKE $7)"
    );
    let page = format!(
        "SELECT i.id, i.account_id, a.person_id, {PAYER} AS payer, i.state, i.net_minor, i.tax_minor, i.total_minor, i.previous_minor, i.currency::text AS currency, i.how,
           (SELECT label FROM billing.payment_method WHERE id = i.method_id) AS method, i.lines, i.changes, i.odd, i.invoice_id,
           (SELECT prefix || lpad(number::text, 5, '0') FROM billing.invoice WHERE id = i.invoice_id) AS invoice, (SELECT id FROM billing.payment WHERE run_item_id = i.id) AS payment_id, i.note
         {filter} ORDER BY i.total_minor DESC, payer, i.id LIMIT $8 OFFSET $9"
    );
    let items = sqlx::query_as(fixed(page))
        .bind(id)
        .bind(&q.state)
        .bind(&q.how)
        .bind(&q.change)
        .bind(&q.odd)
        .bind(&q.line)
        .bind(&search)
        .bind(q.limit.unwrap_or(50).clamp(1, 200))
        .bind(q.offset.unwrap_or(0).max(0))
        .fetch_all(&app.pool)
        .await?;
    let sums = format!("SELECT count(*), coalesce(sum(i.total_minor), 0)::bigint {filter}");
    let (count, total_minor) =
        sqlx::query_as(fixed(sums)).bind(id).bind(&q.state).bind(&q.how).bind(&q.change).bind(&q.odd).bind(&q.line).bind(&search).fetch_one(&app.pool).await?;
    Ok(Json(ItemPage { items, count, total_minor }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RunAction {
    /// `approve`, `start`, `pause`, `resume` or `drop`. Approving needs `billing.refund`.
    pub action: String,
    /// With `start`: bill only about this many payers first, and then pause. Payers who share a bill stay together.
    #[serde(default)]
    pub first: Option<i64>,
    /// With `start`: bill only these payers first, and then pause.
    #[serde(default)]
    pub first_accounts: Vec<Uuid>,
}

/// Approve, start, pause, resume or drop a run. Needs `If-Match`, so nobody starts a run they have not seen.
#[utoipa::path(post, path = "/v1/billing/runs/{id}", operation_id = "changeBillingRun", tag = "Billing", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RunAction,
    responses((status = 200, body = BillingRun), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn act(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<RunAction>) -> Result<Answer> {
    caller.need("billing.write")?;
    let expected = expected_version(&headers)?;
    let mut change = begin!(app, caller, headers, body, &format!("POST /v1/billing/runs/{id} {expected}"));
    let tx = &mut change.tx;
    let row: Option<(Uuid, String, String, i32, Value, bool)> =
        sqlx::query_as("SELECT club_id, kind, state, version, created_by, needs_approval AND approved_by IS NULL FROM billing.run WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (club, kind, state, version, created_by, waits) = row.ok_or_else(|| Error::not_found("billing run"))?;
    caller.need_at("billing.write", club)?;
    if version != expected {
        return Err(Error::stale());
    }
    let (to, done) = match (body.action.as_str(), state.as_str()) {
        ("start", "ready") if kind == "compare" => return Err(Error::conflict("This run was only made to compare. It cannot bill anyone.")),
        ("approve", "ready") if !waits => return Err(Error::conflict("This run does not need to be approved.")),
        ("approve", "ready") => {
            caller.need_at("billing.refund", club)?;
            if created_by["id"] == caller.actor()["id"] {
                return Err(Error::forbidden("You worked this run out. Somebody else has to approve it."));
            }
            ("ready", "billing_run.approved")
        }
        ("start", "ready") if waits => return Err(Error::conflict("Somebody else has to approve this run before it can start.")),
        ("start", "ready") => ("running", "billing_run.started"),
        ("resume", "paused") => ("running", "billing_run.resumed"),
        ("pause", "running") => ("paused", "billing_run.paused"),
        ("drop", "ready" | "previewing" | "failed") => ("dropped", "billing_run.dropped"),
        ("approve" | "start" | "pause" | "resume" | "drop", _) => return Err(Error::conflict(format!("This cannot be done with a run that is {state}."))),
        _ => return Err(Error::invalid("action", "Choose approve, start, pause, resume or drop.")),
    };
    let actor = caller.actor();
    let few = done == "billing_run.started" && (body.first.is_some() || !body.first_accounts.is_empty());
    if done == "billing_run.started" {
        let first: bool = sqlx::query_scalar("SELECT billing.first_run_due($1)").bind(club).fetch_one(&mut **tx).await?;
        if first && !few {
            return Err(Error::invalid(
                "first",
                "This is the first run since the club moved. Choose a small group to bill first, look at how it went, and then go on.",
            ));
        }
    }
    if few {
        let marked = sqlx::query(
            "UPDATE billing.run_item SET first = true WHERE run_id = $1 AND group_no IN (
               SELECT group_no FROM (SELECT group_no, bool_or(account_id = ANY($3)) AS chosen, sum(count(*) FILTER (WHERE total_minor > 0)) OVER (ORDER BY group_no) - count(*) FILTER (WHERE total_minor > 0) AS before,
                 bool_or(total_minor > 0) AS bills FROM billing.run_item WHERE run_id = $1 GROUP BY group_no) g WHERE chosen OR (bills AND before < $2))",
        )
        .bind(id)
        .bind(body.first.unwrap_or(0))
        .bind(&body.first_accounts)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if marked == 0 {
            return Err(Error::invalid("first", "None of these payers are in this run."));
        }
        sqlx::query("UPDATE billing.run SET first_only = true WHERE id = $1").bind(id).execute(&mut **tx).await?;
    }
    if done == "billing_run.approved" {
        sqlx::query("UPDATE billing.run SET approved_by = $2 WHERE id = $1").bind(id).bind(&actor).execute(&mut **tx).await?;
    }
    sqlx::query(
        "UPDATE billing.run SET state = $2, started_by = CASE WHEN $2 = 'running' THEN coalesce(started_by, $3) ELSE started_by END,
           started_at = CASE WHEN $2 = 'running' THEN coalesce(started_at, now()) ELSE started_at END, updated_at = now(), version = version + 1 WHERE id = $1",
    )
    .bind(id)
    .bind(to)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    let detail = few.then(|| json!({ "first": body.first, "first_accounts": body.first_accounts }));
    audit(tx, &actor, done, ("billing_run", id), None, None, detail).await?;
    event(tx, &actor, done, ("billing_run", id), version + 1, json!({})).await?;
    let run = one(tx, id).await?;
    let answer = Answer::new(StatusCode::OK, run.row.version, &run)?;
    let answer = change.finish(&app, answer).await?;
    if to == "running" {
        app.start(Job::Bill(id)).await?;
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn shares_always_come_to_the_whole(amount in 0i64..10_000_000, parts in prop::collection::vec((any::<bool>(), 1i64..1_000_000), 0..5)) {
            let splits: Vec<Split> = parts.iter().map(|(fixed, n)| Split { account_id: Uuid::now_v7(), share_ppm: (!fixed).then_some(*n as i32), amount_minor: fixed.then_some(*n) }).collect();
            let shared = share(amount, Uuid::nil(), &splits);
            prop_assert_eq!(shared.iter().map(|s| s.1).sum::<i64>(), amount);
            prop_assert!(shared.iter().all(|s| s.1 >= 0));
        }
    }

    #[test]
    fn payers_who_share_a_membership_are_billed_together() {
        let id = |n: u128| Uuid::from_u128(n);
        let due = |m: &[u128]| Due { memberships: m.iter().map(|n| id(*n)).collect(), ..Due::default() };
        let key = |n: u128| (id(n), None);
        let all: BTreeMap<Key, Due> = [(key(1), due(&[10])), (key(2), due(&[20])), (key(3), due(&[10, 20])), (key(4), due(&[30]))].into();
        let g = groups(&all);
        assert!(g[&key(1)] == g[&key(2)] && g[&key(2)] == g[&key(3)] && g[&key(3)] != g[&key(4)]);
    }

    #[test]
    fn percents_read_well() {
        assert_eq!((percent(500_000).as_str(), percent(333_333).as_str(), percent(1_000_000).as_str()), ("50%", "33.3333%", "100%"));
    }
}
