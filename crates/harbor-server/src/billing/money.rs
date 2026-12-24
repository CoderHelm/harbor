//! The money of many clubs from above: what became of what was owed, and where the money is.
//! Every number is a sum of lines of the books, and opens to them.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::not_paid::declined;
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

/// A number of the page, and the lines it is made of.
pub(super) struct Number {
    pub(super) name: &'static str,
    half: Half,
    /// The account of the books and the kind of entry.
    pub(super) lines: &'static [(&'static str, &'static str)],
    /// Whether it is read from the other side of the entry.
    pub(super) other_side: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Half {
    /// What payers owe.
    Owed,
    /// Money that has been taken and is not in the bank.
    Held,
    /// Adds up in neither, and stands beside them.
    Beside,
    /// What became of the bills of these days.
    Bills,
}

pub(super) const OWED: &[&str] = &["receivable"];
pub(super) const HELD: &[&str] = &["clearing", "undeposited", "unmatched"];

const fn number(name: &'static str, half: Half, lines: &'static [(&'static str, &'static str)]) -> Number {
    Number { name, half, lines, other_side: false }
}

const fn left(name: &'static str, lines: &'static [(&'static str, &'static str)]) -> Number {
    Number { name, half: Half::Held, lines, other_side: true }
}

pub(super) const NUMBERS: &[Number] = &[
    number("billed", Half::Owed, &[("receivable", "invoice")]),
    number("credit_notes", Half::Owed, &[("receivable", "credit_note"), ("receivable", "overpaid")]),
    number("desk_on_account", Half::Owed, &[("receivable", "desk_sale")]),
    number("desk_returned_to_account", Half::Owed, &[("receivable", "desk_return")]),
    number("paid_with_money", Half::Owed, &[("receivable", "payment"), ("receivable", "there_after_all")]),
    number("paid_with_credit", Half::Owed, &[("receivable", "credit_used")]),
    number("paid_with_gift_cards", Half::Owed, &[("receivable", "gift_card")]),
    number(
        "owed_again",
        Half::Owed,
        &[
            ("receivable", "refund"),
            ("receivable", "note_back"),
            ("receivable", "correction_back"),
            ("receivable", "refund_forgiven"),
            ("receivable", "dispute_lost"),
        ],
    ),
    number("written_off", Half::Owed, &[("receivable", "write_off")]),
    number("brought_over", Half::Owed, &[("receivable", "opening")]),
    number(
        "collected",
        Half::Held,
        &[("clearing", "payment"), ("undeposited", "payment"), ("unmatched", "payment"), ("clearing", "desk_sale"), ("undeposited", "desk_sale")],
    ),
    number(
        "given_back",
        Half::Held,
        &[
            ("clearing", "refund"),
            ("undeposited", "refund"),
            ("unmatched", "refund"),
            ("clearing", "refund_returned"),
            ("undeposited", "refund_returned"),
            ("clearing", "desk_return"),
            ("undeposited", "desk_return"),
        ],
    ),
    number("taken_back_in_disputes", Half::Held, &[("clearing", "dispute_open")]),
    number("won_back_in_disputes", Half::Held, &[("clearing", "dispute_won"), ("clearing", "there_after_all")]),
    left("reached_the_bank", &[("bank", "payout"), ("bank", "deposit")]),
    left("fees", &[("fees", "payout")]),
    left("cash_differences", &[("differences", "deposit")]),
    number("drawer_differences", Half::Held, &[("undeposited", "drawer_count")]),
    number("settled_by_hand", Half::Held, &[("unmatched", "payout_line")]),
    left("of_the_system_before", &[("opening", "payout"), ("opening", "payout_line_found")]),
    number("given_back_from_the_bank", Half::Beside, &[("bank", "refund"), ("bank", "refund_returned"), ("bank", "desk_return")]),
    number("bills", Half::Bills, &[("bill", "billed")]),
    number("bills_credited", Half::Bills, &[("bill", "credited")]),
    number("bills_written_off", Half::Bills, &[("bill", "write_off")]),
    number(
        "bills_paid",
        Half::Bills,
        &[("bill", "payment"), ("bill", "balance"), ("bill", "credit"), ("bill", "gift_card"), ("bill", "refund"), ("bill", "dispute"), ("bill", "to_credit")],
    ),
    number("plan_billed", Half::Beside, &[("plan", "invoice")]),
    number("plan_credited", Half::Beside, &[("plan", "credit_note")]),
];

/// Money moves from one of these to the other, so a number on the other side has counted it.
const COUNTED_ELSEWHERE: &[(&str, &str)] = &[
    ("clearing", "payout"),
    ("unmatched", "payout"),
    ("undeposited", "deposit"),
    ("unmatched", "deposit"),
    ("clearing", "payout_line_found"),
    ("unmatched", "payout_line_found"),
    // What is held back while a dispute is open.
    ("disputes", "dispute_open"),
    ("disputes", "dispute_won"),
    ("disputes", "dispute_lost"),
    ("fees", "payout_line"),
    ("differences", "payout_line"),
];

/// Entries that touch neither what is owed nor money on its way.
const BESIDE: &[&str] = &["correction", "credit_given", "gift_card_given"];

/// Whether the page knows what to make of an entry. One that it does not know still adds up, as `other`.
pub fn known(kind: &str, codes: &[&str]) -> bool {
    let has = |code: &str| NUMBERS.iter().flat_map(|n| n.lines).chain(COUNTED_ELSEWHERE).any(|l| *l == (code, kind));
    let everywhere = OWED.iter().chain(HELD).chain(&["bank", "fees", "disputes", "differences"]);
    // Whatever stands across from a payout or a deposit is a number of its own.
    let across = matches!(kind, "payout" | "deposit" | "payout_line_found");
    let named = BESIDE.contains(&kind) || NUMBERS.iter().flat_map(|n| n.lines).any(|l| l.1 == kind);
    named && codes.iter().all(|c| has(c) || !(across || everywhere.clone().any(|e| e == c)))
}

#[derive(Deserialize, IntoParams, Clone)]
#[into_params(parameter_in = Query)]
pub struct MoneyFind {
    /// `club:<id>`. Left out it is every club you may see.
    pub scope: Option<String>,
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// Amounts are never added across currencies. Left out it is the one most of these clubs use.
    pub currency: Option<String>,
    /// The books as they stood at the end of this day.
    pub as_of: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema, Debug)]
pub struct MoneyPart {
    /// Which number it is, such as `billed` or `collected`. Ask for its lines by this name.
    pub number: String,
    /// Raises what is owed or held when above zero.
    pub amount_minor: i64,
    pub lines: i64,
    pub before_minor: i64,
    /// Whether it is further from the middle of the twelve months before than any of them was. Null unless these are the
    /// days of one whole month with at least six months before it.
    pub unusual: Option<bool>,
}

/// Start and parts come to the end, to the cent.
#[derive(Serialize, ToSchema, Debug)]
pub struct MoneyHalf {
    pub start_minor: i64,
    pub end_minor: i64,
    pub before_start_minor: i64,
    pub parts: Vec<MoneyPart>,
    /// Entries that belong to no number. Zero, unless something is wrong.
    pub other_minor: i64,
    /// The same as `unusual`, for what it comes to in the end.
    pub end_unusual: Option<bool>,
}

/// Money that is not in the bank yet, by where it is.
#[derive(Serialize, ToSchema, Debug)]
pub struct HeldBy {
    /// `clearing` for money at a provider, `undeposited` for cash and checks, `unmatched` for parts of payouts and deposits
    /// nobody has placed.
    pub code: String,
    pub provider: Option<String>,
    pub amount_minor: i64,
}

/// Payments that were asked for and have no answer yet. They are in none of the other numbers.
#[derive(Serialize, FromRow, ToSchema, Debug)]
pub struct Asked {
    pub count: i64,
    pub amount_minor: i64,
}

/// The bills made out in these days, and what was paid on them until `as_of`, whenever that was.
#[derive(Serialize, ToSchema, Debug)]
pub struct BillsPaid {
    /// What they came to, less credit notes and what was written off.
    pub to_pay_minor: i64,
    pub paid_minor: i64,
    pub open_minor: i64,
    /// The bills of the time before, the same number of days after its end.
    pub before_to_pay_minor: i64,
    pub before_paid_minor: i64,
    pub before_as_of: NaiveDate,
}

#[derive(Serialize, ToSchema, Debug)]
pub struct Money {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// The time before that it is compared with: whole months with whole months, the first days of a month with the same days
    /// of the month before, and otherwise as many days.
    pub before_from: NaiveDate,
    pub before_to: NaiveDate,
    /// The last day whose entries are in it.
    pub as_of: NaiveDate,
    pub currency: String,
    /// Every currency these clubs use.
    pub currencies: Vec<String>,
    pub clubs: i64,
    /// False when you see only some of the clubs of this organization.
    pub whole: bool,
    pub owed: MoneyHalf,
    /// Taken and not in the bank.
    pub held: MoneyHalf,
    /// They come to the end of `held`.
    pub held_by: Vec<HeldBy>,
    /// Now, whatever days were asked for.
    pub asked: Asked,
    pub beside: Vec<MoneyPart>,
    /// Held back by the provider while disputes are open, on the last day.
    pub in_disputes_minor: i64,
    pub bills: BillsPaid,
}

/// What a question is about, once it is known that the caller may ask it.
pub(super) struct About {
    pub(super) clubs: Vec<Uuid>,
    whole: bool,
    pub(super) currency: String,
    currencies: Vec<String>,
    pub(super) as_of: NaiveDate,
}

/// One look at the books for a whole answer, so that what is added in this moment is in all of its numbers or in none.
pub(super) async fn read_only(app: &App) -> Result<sqlx::Transaction<'static, sqlx::Postgres>> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    Ok(tx)
}

pub(super) async fn about(db: &mut PgConnection, caller: &Caller, q: &MoneyFind) -> Result<About> {
    if q.from > q.to || q.to.signed_duration_since(q.from).num_days() > 3700 {
        return Err(Error::invalid("to", "Choose a last day on or after the first, at most ten years later."));
    }
    let may = caller.clubs("billing.read")?;
    let unknown = || Error::invalid("scope", "Choose one of your clubs.");
    let one: Option<Uuid> = match q.scope.as_deref() {
        None => None,
        Some(s) => Some(s.strip_prefix("club:").and_then(|id| id.parse().ok()).ok_or_else(unknown)?),
    };
    if let (Some(one), Some(may)) = (one, &may)
        && !may.contains(&one)
    {
        return Err(unknown());
    }
    let whole = may.is_none();
    let only = one.map(|c| vec![c]).or(may);
    let clubs: Vec<(Uuid, String, NaiveDate)> =
        sqlx::query_as("SELECT id, currency::text, platform.today(id) FROM platform.club WHERE $1::uuid[] IS NULL OR id = ANY($1) ORDER BY id")
            .bind(&only)
            .fetch_all(&mut *db)
            .await?;
    if one.is_some() && clubs.is_empty() {
        return Err(unknown());
    }
    let mut uses: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, currency, _) in &clubs {
        *uses.entry(currency).or_default() += 1;
    }
    let currency = match &q.currency {
        Some(c) if clubs.is_empty() || uses.contains_key(c.as_str()) => c.clone(),
        Some(_) => return Err(Error::invalid("currency", "None of these clubs uses this currency.")),
        None => uses.iter().max_by_key(|u| u.1).map_or_else(|| "USD".into(), |u| u.0.to_string()),
    };
    let today = clubs.iter().map(|c| c.2).max().unwrap_or(q.to);
    let currencies = uses.keys().map(|c| c.to_string()).collect();
    let clubs = clubs.iter().filter(|c| c.1 == currency).map(|c| c.0).collect();
    Ok(About { clubs, whole, currency, currencies, as_of: q.as_of.unwrap_or(today).min(today) })
}

/// The first day of a month, and of the next one when it is not the first already.
fn month_from(day: NaiveDate) -> NaiveDate {
    let first = day.with_day(1).unwrap_or(day);
    if first == day { day } else { first + Months::new(1) }
}

fn ends_month(day: NaiveDate) -> bool {
    (day + Days::new(1)).day() == 1
}

/// The time before: whole months for whole months, the same days for the first days of a month, and otherwise as many days.
pub(super) fn before(from: NaiveDate, to: NaiveDate) -> (NaiveDate, NaiveDate) {
    let end = from - Days::new(1);
    if from.day() == 1 && ends_month(to) {
        let months = (to.year() - from.year()) * 12 + to.month() as i32 - from.month() as i32 + 1;
        return (from - Months::new(months as u32), end);
    }
    if from.day() == 1 && (from.year(), from.month()) == (to.year(), to.month()) {
        return (from - Months::new(1), to - Months::new(1));
    }
    (from - Days::new((to - from).num_days() as u64 + 1), end)
}

pub(super) const EVER: NaiveDate = NaiveDate::from_ymd_opt(1900, 1, 1).unwrap();

#[derive(FromRow)]
pub(super) struct Sum {
    pub(super) key: Option<String>,
    pub(super) code: String,
    pub(super) kind: String,
    pub(super) amount: i64,
    lines: i64,
}

/// Leaves only a part of the sums.
#[derive(Default)]
pub(super) struct Only {
    pub(super) way: Option<String>,
    pub(super) plan: Option<Uuid>,
    /// Accounts at providers.
    pub(super) providers: Option<Vec<Uuid>>,
}

/// Sums of some days as they stood on `as_of`: whole months from their sums, the days around them from theirs.
/// `key` is a column to tell them apart by, or NULL.
async fn sums(db: &mut PgConnection, a: &About, key: &str, from: NaiveDate, to: NaiveDate, as_of: NaiveDate) -> Result<Vec<Sum>> {
    sums_of(db, a, key, from, to, as_of, &Only::default()).await
}

pub(super) async fn sums_of(db: &mut PgConnection, a: &About, key: &str, from: NaiveDate, to: NaiveDate, as_of: NaiveDate, only: &Only) -> Result<Vec<Sum>> {
    let first = month_from(from);
    let end = if ends_month(to) { to + Days::new(1) } else { to.with_day(1).unwrap_or(to) };
    // Without a whole month in it, the days are all there is.
    let (first, end) = if first < end { (first, end) } else { (to + Days::new(1), to + Days::new(1)) };
    let sql = format!(
        "SELECT {key} AS key, code, kind, sum(amount_minor)::bigint AS amount, sum(lines)::bigint AS lines FROM (
           SELECT club_id, code, kind, how, provider_account_id, plan_id, amount_minor, lines FROM billing.money_by_month
             WHERE club_id = ANY($1) AND currency = $2 AND month >= $5 AND month < $6
           UNION ALL SELECT club_id, code, kind, how, provider_account_id, plan_id, amount_minor, lines FROM billing.money_by_day
             WHERE club_id = ANY($1) AND currency = $2 AND day >= $3 AND day < $5
           UNION ALL SELECT club_id, code, kind, how, provider_account_id, plan_id, amount_minor, lines FROM billing.money_by_day
             WHERE club_id = ANY($1) AND currency = $2 AND day >= $6 AND day <= $4 AND $5 < $6
           UNION ALL SELECT club_id, code, kind, how, provider_account_id, plan_id, -amount_minor, -lines FROM billing.money_by_day
             WHERE club_id = ANY($1) AND currency = $2 AND day BETWEEN $3 AND $4 AND known_on > $7) x
         WHERE ($8::text IS NULL OR how = $8) AND ($9::uuid IS NULL OR plan_id = $9) AND ($10::uuid[] IS NULL OR provider_account_id = ANY($10))
         GROUP BY 1, 2, 3"
    );
    let sums = sqlx::query_as(fixed(sql)).bind(&a.clubs).bind(&a.currency).bind(from).bind(to).bind(first).bind(end).bind(as_of);
    Ok(sums.bind(&only.way).bind(only.plan).bind(&only.providers).fetch_all(db).await?)
}

/// The sum of a number, and how many lines it has.
pub(super) fn of(n: &Number, sums: &[Sum]) -> (i64, i64) {
    let (amount, lines) = sums.iter().filter(|s| n.lines.contains(&(s.code.as_str(), s.kind.as_str()))).fold((0, 0), |t, s| (t.0 + s.amount, t.1 + s.lines));
    (if n.other_side { -amount } else { amount }, lines)
}

pub(super) fn on(codes: &[&str], sums: &[Sum]) -> i64 {
    sums.iter().filter(|s| codes.contains(&s.code.as_str())).map(|s| s.amount).sum()
}

/// The twelve months before a month, the last one first. Nothing when fewer than six of them have anything in the books.
async fn months_before(db: &mut PgConnection, a: &About, from: NaiveDate, to: NaiveDate) -> Result<Vec<Vec<Sum>>> {
    if from.day() != 1 || !ends_month(to) || from + Months::new(1) != to + Days::new(1) || a.as_of < to {
        return Ok(vec![]);
    }
    let since = from - Months::new(12);
    let rows: Vec<Sum> = sqlx::query_as(
        "SELECT month::text AS key, code, kind, sum(amount_minor)::bigint AS amount, sum(lines)::bigint AS lines FROM (
           SELECT month, code, kind, amount_minor, lines FROM billing.money_by_month WHERE club_id = ANY($1) AND currency = $2 AND month >= $3 AND month < $4 AND code NOT IN ('plan', 'bill')
           UNION ALL SELECT date_trunc('month', day)::date, code, kind, -amount_minor, -lines FROM billing.money_by_day
             WHERE club_id = ANY($1) AND currency = $2 AND day >= $3 AND day < $4 AND known_on > $5 AND code NOT IN ('plan', 'bill')) x
         GROUP BY 1, 2, 3",
    )
    .bind(&a.clubs)
    .bind(&a.currency)
    .bind(since)
    .bind(from)
    .bind(a.as_of)
    .fetch_all(db)
    .await?;
    let mut months: Vec<Vec<Sum>> = (0..12).map(|_| Vec::new()).collect();
    for s in rows {
        let month: Option<NaiveDate> = s.key.as_deref().and_then(|m| m.parse().ok());
        if let Some(back) = month.map(|m| (from.year() - m.year()) * 12 + from.month() as i32 - m.month() as i32)
            && let Some(its) = months.get_mut(back as usize - 1)
        {
            its.push(s);
        }
    }
    while months.last().is_some_and(Vec::is_empty) {
        months.pop();
    }
    if months.len() < 6 {
        months.clear();
    }
    Ok(months)
}

/// Further from the middle of the months before than any of them was.
fn unusual(now: i64, before: &[i64]) -> Option<bool> {
    let mut all = before.to_vec();
    all.sort_unstable();
    let half = all.len() / 2;
    // Twice the middle, so that nothing is rounded.
    let middle = all.get(half)? + all.get(all.len() - 1 - half)?;
    let far = all.iter().map(|m| (2 * m - middle).abs()).max()?;
    Some((2 * now - middle).abs() > far)
}

fn part(n: &Number, now: &[Sum], then: &[Sum], months: &[Vec<Sum>]) -> MoneyPart {
    let (amount_minor, lines) = of(n, now);
    let before: Vec<i64> = months.iter().map(|m| of(n, m).0).collect();
    MoneyPart { number: n.name.into(), amount_minor, lines, before_minor: of(n, then).0, unusual: unusual(amount_minor, &before) }
}

fn parts(half: Half, now: &[Sum], then: &[Sum], months: &[Vec<Sum>]) -> Vec<MoneyPart> {
    NUMBERS.iter().filter(|n| n.half == half).map(|n| part(n, now, then, months)).collect()
}

/// What the books of some days are held against.
struct Then {
    /// Up to the day before the first.
    start: Vec<Sum>,
    before: Vec<Sum>,
    /// What came between the time before and the first day. Only when that is a part of a month.
    between: Vec<Sum>,
    months: Vec<Vec<Sum>>,
}

fn half(half: Half, codes: &[&str], now: &[Sum], then: &Then) -> MoneyHalf {
    let parts = parts(half, now, &then.before, &then.months);
    let (start_minor, change) = (on(codes, &then.start), on(codes, now));
    let other_minor = change - parts.iter().map(|p| p.amount_minor).sum::<i64>();
    if other_minor != 0 {
        tracing::error!(alarm = "money_unnamed", other_minor, "entries in the books belong to no number of the payments page");
    }
    let mut end = start_minor;
    let mut ends = Vec::new();
    for month in &then.months {
        ends.push(end);
        end -= on(codes, month);
    }
    let end_minor = start_minor + change;
    let before_start_minor = start_minor - on(codes, &then.between) - on(codes, &then.before);
    MoneyHalf { start_minor, end_minor, before_start_minor, parts, other_minor, end_unusual: unusual(end_minor, &ends) }
}

/// The provider of each account that some sums are told apart by.
async fn providers(db: &mut PgConnection, ids: impl Iterator<Item = &String>) -> Result<BTreeMap<String, String>> {
    let ids: Vec<Uuid> = ids.filter_map(|id| id.parse().ok()).collect();
    Ok(sqlx::query_as("SELECT id::text, provider FROM billing.provider_account WHERE id = ANY($1)").bind(ids).fetch_all(db).await?.into_iter().collect())
}

/// What became of what was owed, and where the money is, for some days of the clubs you may see.
#[utoipa::path(get, path = "/v1/money", operation_id = "readMoney", tag = "Billing", params(MoneyFind),
    responses((status = 200, body = Money), (status = 422, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<MoneyFind>) -> Result<Json<Money>> {
    let mut tx = read_only(&app).await?;
    let a = about(&mut tx, &caller, &q).await?;
    let (before_from, before_to) = before(q.from, q.to);
    // By provider, since the books of many years are added up here only once.
    let start = sums(&mut tx, &a, "provider_account_id::text", EVER, q.from - Days::new(1), a.as_of).await?;
    let now = sums(&mut tx, &a, "provider_account_id::text", q.from, q.to, a.as_of).await?;
    let then = sums(&mut tx, &a, "NULL::text", before_from, before_to, a.as_of).await?;
    let gap = before_to + Days::new(1);
    let between = if gap < q.from { sums(&mut tx, &a, "NULL::text", gap, q.from - Days::new(1), a.as_of).await? } else { vec![] };
    let months = months_before(&mut tx, &a, q.from, q.to).await?;
    let before_as_of = before_to + (a.as_of - q.to).max(chrono::TimeDelta::zero());
    let bills_then = sums(&mut tx, &a, "NULL::text", before_from, before_to, before_as_of).await?;
    let asked = sqlx::query_as(
        "SELECT count(*) AS count, coalesce(sum(amount_minor), 0)::bigint AS amount_minor FROM billing.payment WHERE state IN ('sent', 'unknown', 'pending') AND club_id = ANY($1) AND currency = $2",
    )
    .bind(&a.clubs)
    .bind(&a.currency)
    .fetch_one(&mut *tx)
    .await?;
    let names = providers(&mut tx, start.iter().chain(&now).filter_map(|s| s.key.as_ref())).await?;
    drop(tx);
    let mut held_by: BTreeMap<(usize, Option<&String>), i64> = BTreeMap::new();
    for s in start.iter().chain(&now) {
        if let Some(code) = HELD.iter().position(|c| *c == s.code) {
            // What nobody has placed is one line, whoever paid it out.
            let provider = s.key.as_ref().filter(|_| HELD[code] == "clearing").and_then(|k| names.get(k));
            *held_by.entry((code, provider)).or_default() += s.amount;
        }
    }
    let held_by = held_by
        .into_iter()
        .filter(|h| h.1 != 0)
        .map(|((code, provider), amount_minor)| HeldBy { code: HELD[code].into(), provider: provider.cloned(), amount_minor })
        .collect();
    let bills = |sums: &[Sum]| {
        let of = |name: &str| NUMBERS.iter().find(|n| n.name == name).map_or(0, |n| of(n, sums).0);
        (of("bills") - of("bills_credited") - of("bills_written_off"), of("bills_paid"))
    };
    let ((to_pay_minor, paid_minor), (before_to_pay_minor, before_paid_minor)) = (bills(&now), bills(&bills_then));
    let then = Then { start, before: then, between, months };
    Ok(Json(Money {
        from: q.from,
        to: q.to,
        before_from,
        before_to,
        as_of: a.as_of,
        clubs: a.clubs.len() as i64,
        whole: a.whole,
        owed: half(Half::Owed, OWED, &now, &then),
        held: half(Half::Held, HELD, &now, &then),
        held_by,
        asked,
        beside: parts(Half::Beside, &now, &then.before, &then.months),
        in_disputes_minor: on(&["disputes"], &then.start) + on(&["disputes"], &now),
        bills: BillsPaid { to_pay_minor, paid_minor, open_minor: to_pay_minor - paid_minor, before_to_pay_minor, before_paid_minor, before_as_of },
        currency: a.currency,
        currencies: a.currencies,
    }))
}

#[derive(Serialize, ToSchema, Debug)]
pub struct MoneyBy {
    /// The id of the club or plan, the way of paying, or the provider. Empty for what has none.
    pub key: Option<String>,
    pub name: Option<String>,
    pub parts: Vec<MoneyPart>,
    /// What was declined in these days, each bill once. Null where it cannot be told apart like this.
    pub failed_minor: Option<i64>,
    /// What is owed at the end of the last day. Only by club.
    pub owed_minor: Option<i64>,
    /// What is not in the bank at the end of the last day. Only by club and by provider.
    pub held_minor: Option<i64>,
}

#[derive(Default)]
struct Apart {
    now: Vec<Sum>,
    then: Vec<Sum>,
    owed: i64,
    held: i64,
    failed: i64,
}

/// The same numbers told apart. What a row does not have is not known for it: a bill has no way of paying.
#[utoipa::path(get, path = "/v1/money/by/{what}", operation_id = "readMoneyBy", tag = "Billing", params(("what" = String, Path, description = "`club`, `plan`, `way` or `provider`"), MoneyFind),
    responses((status = 200, body = [MoneyBy]), (status = 422, body = Problem)))]
pub async fn by(State(app): State<App>, caller: Caller, Path(what): Path<String>, Query(q): Query<MoneyFind>) -> Result<Json<Vec<MoneyBy>>> {
    caller.need_any(&["billing.read"])?;
    let (key, names) = match what.as_str() {
        "club" => ("club_id::text", "SELECT id::text, name FROM platform.club WHERE id::text = ANY($1)"),
        "plan" => ("plan_id::text", "SELECT id::text, name FROM catalog.plan WHERE id::text = ANY($1)"),
        "way" => ("how", "SELECT NULL::text, NULL::text WHERE $1::text[] IS NULL"),
        "provider" => ("provider_account_id::text", "SELECT DISTINCT provider, provider FROM billing.provider_account WHERE provider = ANY($1)"),
        _ => return Err(Error::invalid("what", "Choose club, plan, way or provider.")),
    };
    let mut tx = read_only(&app).await?;
    let a = about(&mut tx, &caller, &q).await?;
    let (before_from, before_to) = before(q.from, q.to);
    let mut now = sums(&mut tx, &a, key, q.from, q.to, a.as_of).await?;
    let mut then = sums(&mut tx, &a, key, before_from, before_to, a.as_of).await?;
    let ends = matches!(what.as_str(), "club" | "provider");
    let mut start = if ends { sums(&mut tx, &a, key, EVER, q.from - Days::new(1), a.as_of).await? } else { vec![] };
    let failed = if what == "plan" { vec![] } else { declined(&mut tx, &a, q.from, q.to, a.as_of).await? };
    let by_provider = what == "provider";
    let accounts: Vec<String> = failed.iter().filter(|_| by_provider).filter_map(|d| d.provider_account_id.map(|p| p.to_string())).collect();
    // A club has an account of its own at a provider, and the page is about the provider.
    let whose = if by_provider {
        providers(&mut tx, now.iter().chain(&then).chain(&start).filter_map(|s| s.key.as_ref()).chain(&accounts)).await?
    } else {
        BTreeMap::new()
    };
    if by_provider {
        for s in now.iter_mut().chain(&mut then).chain(&mut start) {
            s.key = s.key.as_ref().and_then(|k| whose.get(k).cloned());
        }
    }
    let mut rows: BTreeMap<Option<String>, Apart> = BTreeMap::new();
    for s in start.iter().chain(&now).filter(|_| ends) {
        let row = rows.entry(s.key.clone()).or_default();
        row.owed += if OWED.contains(&s.code.as_str()) { s.amount } else { 0 };
        row.held += if HELD.contains(&s.code.as_str()) { s.amount } else { 0 };
    }
    for s in now {
        rows.entry(s.key.clone()).or_default().now.push(s);
    }
    for s in then {
        rows.entry(s.key.clone()).or_default().then.push(s);
    }
    for d in &failed {
        let key = match what.as_str() {
            "club" => Some(d.club_id.to_string()),
            "way" => Some(d.how.clone()),
            _ => d.provider_account_id.and_then(|p| whose.get(&p.to_string()).cloned()),
        };
        rows.entry(key).or_default().failed += d.amount_minor;
    }
    let keys: Vec<String> = rows.keys().flatten().cloned().collect();
    let names: BTreeMap<String, String> = sqlx::query_as(names).bind(keys).fetch_all(&mut *tx).await?.into_iter().collect();
    let out = rows.into_iter().filter_map(|(key, row)| {
        let has = |n: &&Number| match what.as_str() {
            "club" => !n.name.starts_with("plan_") && n.half != Half::Bills,
            "plan" => n.name.starts_with("plan_"),
            // What is owed has neither a way of paying nor a provider.
            _ => n.half == Half::Held || n.name == "given_back_from_the_bank",
        };
        let parts: Vec<MoneyPart> =
            NUMBERS.iter().filter(has).map(|n| part(n, &row.now, &row.then, &[])).filter(|p| p.lines != 0 || p.before_minor != 0).collect();
        let nothing = parts.is_empty() && row.failed == 0 && row.held == 0 && (what != "club" || row.owed == 0);
        (!nothing).then(|| MoneyBy {
            name: key.as_ref().and_then(|k| names.get(k).cloned()),
            key,
            parts,
            failed_minor: (what != "plan").then_some(row.failed),
            owed_minor: (what == "club").then_some(row.owed),
            held_minor: ends.then_some(row.held),
        })
    });
    Ok(Json(out.collect()))
}

/// Moves what has been added into the sums.
pub async fn add_up(app: &App) -> Result<()> {
    sqlx::query("SELECT billing.add_up_money()").execute(&app.pool).await?;
    Ok(())
}

/// Holds the sums of a club against the lines they are made of, and puts them right. The last two months
/// are looked at every night and the ones before them one a night.
pub async fn check_sums(app: &App, club: Uuid, now: DateTime<Utc>) -> Result<i64> {
    let this = now.date_naive().with_day(1).unwrap_or(now.date_naive());
    let older = Months::new(2 + (now.timestamp() / 86_400 % 24) as u32);
    let mut wrong = 0;
    for (since, until) in [(this - Months::new(1), this + Months::new(1)), (this - older, this - older + Months::new(1))] {
        let mut tx = app.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('billing.add_up_money'))").execute(&mut *tx).await?;
        wrong +=
            sqlx::query_scalar::<_, i64>("SELECT billing.mend_money($1, $2, $3)").bind(club).bind(since).bind(until - Days::new(1)).fetch_one(&mut *tx).await?;
        tx.commit().await?;
    }
    let listed: i64 = sqlx::query_scalar("SELECT billing.mend_not_banked($1)").bind(club).fetch_one(&app.pool).await?;
    if listed != 0 {
        tracing::error!(alarm = "money_sums", %club, listed, "the list of payments that are not in the bank did not match them and has been put right");
    }
    if wrong != 0 {
        tracing::error!(alarm = "money_sums", %club, wrong, "sums of the payments page did not match their lines and have been put right");
    }
    Ok(wrong)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn no_line_is_in_two_numbers_of_a_page() {
        let all: Vec<_> = NUMBERS.iter().flat_map(|n| n.lines).chain(COUNTED_ELSEWHERE).collect();
        let once: std::collections::BTreeSet<_> = all.iter().collect();
        assert_eq!(all.len(), once.len());
    }

    #[test]
    fn whole_months_are_held_against_whole_months() {
        assert_eq!(before(day("2026-11-01"), day("2026-11-30")), (day("2026-10-01"), day("2026-10-31")));
        assert_eq!(before(day("2026-01-01"), day("2026-03-31")), (day("2025-10-01"), day("2025-12-31")));
        assert_eq!(before(day("2026-11-10"), day("2026-11-16")), (day("2026-11-03"), day("2026-11-09")));
    }

    #[test]
    fn the_first_days_of_a_month_are_held_against_the_same_days() {
        assert_eq!(before(day("2026-11-01"), day("2026-11-23")), (day("2026-10-01"), day("2026-10-23")));
        assert_eq!(before(day("2026-03-01"), day("2026-03-30")), (day("2026-02-01"), day("2026-02-28")));
        assert_eq!(before(day("2026-10-20"), day("2026-11-05")), (day("2026-10-03"), day("2026-10-19")));
    }

    #[test]
    fn only_what_no_month_before_had_is_unusual() {
        let before = [100, 110, 90, 105, 95, 100];
        assert_eq!(unusual(110, &before), Some(false));
        assert_eq!(unusual(111, &before), Some(true));
        assert_eq!(unusual(89, &before), Some(true));
        assert_eq!(unusual(1, &[0; 12]), Some(true));
        assert_eq!(unusual(0, &[0; 12]), Some(false));
        assert_eq!(unusual(5, &[]), None);
    }

    #[test]
    fn an_entry_nobody_has_defined_is_not_known() {
        assert!(known("payment", &["clearing", "receivable", "credit"]));
        assert!(known("desk_sale", &["undeposited", "receivable", "desk_sales", "sales_tax"]));
        assert!(!known("raffle", &["undeposited", "income"]));
        assert!(!known("payout", &["bank", "clearing", "raffle"]), "part of a payout that no number has");
        assert!(!known("write_off", &["clearing", "write_offs"]));
    }

    /// Kinds that no test posts are found by their names in the source.
    #[test]
    fn every_kind_that_is_posted_is_defined() {
        fn files(dir: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() {
                    files(&e, out);
                } else if e.extension().is_some_and(|x| x == "rs") {
                    out.push(std::fs::read_to_string(e).unwrap());
                }
            }
        }
        let mut all = Vec::new();
        files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
        let mut found = std::collections::BTreeSet::new();
        for text in all.iter().filter(|t| t.contains("Post {")) {
            let text = text.split("#[cfg(test)]").next().unwrap();
            for (n, _) in text.match_indices("Post {") {
                let body = text[n..].split('}').next().unwrap();
                if let Some(kind) = body.split("kind: \"").nth(1) {
                    found.insert(kind.split('"').next().unwrap().to_string());
                }
            }
            for call in ["post(tx, p(\"", "posted(\"", ".post(\""] {
                found.extend(text.split(call).skip(1).filter_map(|t| t.split('"').next()).map(String::from));
            }
        }
        assert!(found.len() > 15, "{found:?}");
        let unknown: Vec<_> = found.iter().filter(|k| !known(k, &[])).collect();
        assert!(unknown.is_empty(), "say in billing/money.rs which number these belong to: {unknown:?}");
    }
}
