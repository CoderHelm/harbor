//! The rows behind each number of the payments page. They come to it, to the cent.

use std::collections::{BTreeMap, HashSet};

use axum::Json;
use axum::extract::{Query, State};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::find_payments::{Means, meanings};
use super::ledger::PAYER;
use super::money::{About, EVER, HELD, MoneyFind, NUMBERS, Number, OWED, Only, about, of, on, read_only, sums_of};
use super::not_paid::declined;
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::people::like;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MoneyLinesFind {
    /// The name of a number on `/v1/money`, or `owed` and `held` for what is owed or on its way at the end of the last day,
    /// or `failed` for the bills that were declined.
    pub number: String,
    /// Only one way of paying, `desk` for what is sold at a desk.
    pub way: Option<String>,
    /// Only one plan, for `plan_billed` and `plan_credited`.
    pub plan_id: Option<Uuid>,
    /// Only what went through one provider.
    pub provider: Option<String>,
    /// Only one reason, for `failed`.
    pub cause: Option<String>,
    /// Only what was paid later, or what was not, for `failed`.
    pub saved: Option<bool>,
    /// `clearing`, `undeposited` or `unmatched`, for `held`.
    pub code: Option<String>,
    /// One to six words: a payer, an invoice, a reference or an amount. What is owed is not found by its amount.
    pub search: Option<String>,
    /// `next` of the page you have.
    pub after: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Serialize, ToSchema, Debug)]
pub struct MoneyLine {
    pub id: Uuid,
    /// The day it is in the books. For `owed` it is the day since when something has been owed.
    pub day: NaiveDate,
    pub club_id: Uuid,
    pub club: String,
    /// What was posted, such as `payment` or `refund`. For `held` also `payout_line`, `deposit` or `desk` for what is not a
    /// payment, and `rest` for what cannot be told apart.
    pub kind: String,
    /// The bill, payment, refund, dispute, payout or other record behind it.
    pub source_id: Option<Uuid>,
    pub payment_id: Option<Uuid>,
    pub account_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub way: Option<String>,
    /// Why it was declined, for `failed`.
    pub detail: Option<String>,
    /// The number of the bill, or of the first one a payment paid.
    pub invoice: Option<String>,
    /// What the provider or the bank calls it.
    pub reference: Option<String>,
    pub amount_minor: i64,
}

#[derive(Serialize, ToSchema, Debug)]
pub struct MoneyLines {
    pub rows: Vec<MoneyLine>,
    pub next: Option<String>,
    /// How many there are, not only on this page. Null for `owed`, which is added up without counting who owes.
    pub lines: Option<i64>,
    /// A search stops counting at 10,000. Then there are more, and their sum is not known.
    pub at_least: bool,
    pub amount_minor: Option<i64>,
    pub currency: String,
}

const COUNTED: i64 = 10_000;

#[derive(FromRow, Debug)]
struct Row {
    id: Uuid,
    day: NaiveDate,
    club_id: Uuid,
    kind: String,
    source_id: Option<Uuid>,
    payment_id: Option<Uuid>,
    account_id: Option<Uuid>,
    way: Option<String>,
    detail: Option<String>,
    reference: Option<String>,
    amount_minor: i64,
}

/// One word of a search, and whatever it can be.
#[derive(Default)]
struct Word {
    amount: Option<i64>,
    accounts: Vec<Uuid>,
    /// Payments, bills, payouts and deposits, with what came after them.
    sources: Vec<Uuid>,
}

impl Word {
    fn fits(&self, r: &Row, accounts: &HashSet<Uuid>, sources: &HashSet<Uuid>) -> bool {
        self.amount == Some(r.amount_minor.abs())
            || r.account_id.is_some_and(|a| accounts.contains(&a))
            || [Some(r.id), r.source_id, r.payment_id].into_iter().flatten().any(|s| sources.contains(&s))
    }
}

async fn words(db: &mut PgConnection, clubs: &[Uuid], text: &str) -> Result<Vec<Word>> {
    if text.split_whitespace().count() > 6 || text.chars().count() > 200 {
        return Err(Error::invalid("search", "Use at most six words."));
    }
    let mut out = Vec::new();
    for text in text.split_whitespace() {
        let means = meanings(text);
        if means.is_empty() {
            return Err(Error::invalid("search", "Use a payer, an invoice, a reference or an amount."));
        }
        let mut word = Word::default();
        for m in &means {
            let (mut accounts, mut others) = (None, None);
            match m {
                Means::Amount(minor) => {
                    word.amount = Some(*minor);
                    continue;
                }
                Means::Name(name) => {
                    accounts = Some(
                        sqlx::query_scalar(
                            "SELECT a.id FROM people.person n JOIN billing.account a ON a.person_id = n.id WHERE a.club_id = ANY($2) AND lower(n.first_name || ' ' || n.last_name || ' ' || coalesce(n.preferred_name, '')) LIKE $1
                             UNION SELECT a.id FROM people.company n JOIN billing.account a ON a.company_id = n.id WHERE a.club_id = ANY($2) AND lower(n.name) LIKE $1",
                        )
                        .bind(like(name)),
                    );
                }
                Means::Invoice(prefix, number) => {
                    others = Some(
                        sqlx::query_scalar(
                            "WITH its AS (SELECT id FROM billing.invoice WHERE club_id = ANY($1) AND number = $2 AND (lower(prefix) = $3 OR $3 = ''))
                             SELECT id FROM its UNION SELECT n.id FROM billing.invoice n JOIN its ON n.credits_id = its.id",
                        )
                        .bind(clubs)
                        .bind(*number)
                        .bind(prefix),
                    );
                }
                Means::Reference(reference) => {
                    others = Some(
                        sqlx::query_scalar(
                            "SELECT o.id FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = ANY($1) AND o.provider_ref = $2
                             UNION SELECT id FROM billing.deposit WHERE club_id = ANY($1) AND lower(reference) = lower($2)",
                        )
                        .bind(clubs)
                        .bind(reference),
                    );
                }
                Means::LastFour(_) | Means::Day(_) => {}
            }
            if let Some(q) = accounts {
                word.accounts.extend(q.bind(clubs).fetch_all(&mut *db).await?);
            }
            if let Some(q) = others {
                word.sources.extend(q.fetch_all(&mut *db).await?);
            }
            let mut payments = QueryBuilder::<Postgres>::new("SELECT p.id FROM billing.payment p WHERE p.club_id = ANY(");
            payments.push_bind(clubs.to_vec()).push(") AND ");
            m.push(&mut payments, clubs);
            let payments: Vec<Uuid> = payments.build_query_scalar().fetch_all(&mut *db).await?;
            word.sources.extend(
                sqlx::query_scalar::<_, Uuid>(
                    "SELECT unnest($1::uuid[]) UNION SELECT id FROM billing.refund WHERE payment_id = ANY($1) UNION SELECT id FROM billing.dispute WHERE payment_id = ANY($1)",
                )
                .bind(payments)
                .fetch_all(&mut *db)
                .await?,
            );
        }
        out.push(word);
    }
    // Begin with what leaves the fewest.
    out.sort_by_key(|w| w.amount.is_some());
    Ok(out)
}

/// What a page of rows is taken from.
struct Page {
    after: Option<(NaiveDate, Uuid)>,
    limit: i64,
}

/// The lines of the books, or of the bills, that a number adds up.
struct Lines<'a> {
    a: &'a About,
    from: NaiveDate,
    to: NaiveDate,
    n: &'a Number,
    only: &'a Only,
    words: &'a [Word],
}

impl Lines<'_> {
    /// The newest of each kind, and of these the newest: nobody has to read a whole month to see fifty rows.
    fn sql(&self, what: &str, page: &Page) -> QueryBuilder<Postgres> {
        let view = match self.n.lines[0].0 {
            "bill" => "bill_line",
            "plan" => "plan_line",
            _ => "money_line",
        };
        // Everything the first word can mean is a search of its own, so that each of them has an index.
        let first: Vec<Option<(bool, &Word)>> = match self.words.first() {
            None => vec![None],
            Some(w) => [(true, w.amount.is_some()), (false, !w.sources.is_empty() || !w.accounts.is_empty())]
                .into_iter()
                .filter(|b| b.1)
                .map(|b| Some((b.0, w)))
                .collect(),
        };
        let mut sql = QueryBuilder::new(format!("SELECT {what} FROM ("));
        let mut any = false;
        for (code, kind) in self.n.lines {
            for word in &first {
                sql.push(if any { " UNION (" } else { "(" });
                any = true;
                sql.push(format!("SELECT x.id, x.day, x.club_id, x.kind, x.source_id, x.payment_id, x.account_id, x.how AS way, x.amount_minor FROM billing.{view} x WHERE x.code = '{code}' AND x.kind = '{kind}' AND x.club_id = ANY("))
                    .push_bind(self.a.clubs.clone());
                sql.push(") AND x.currency = ")
                    .push_bind(self.a.currency.clone())
                    .push(" AND x.day BETWEEN ")
                    .push_bind(self.from)
                    .push(" AND ")
                    .push_bind(self.to);
                sql.push(" AND x.known_on <= ").push_bind(self.a.as_of);
                if let Some(way) = &self.only.way {
                    sql.push(" AND x.how = ").push_bind(way.clone());
                }
                if let Some(plan) = self.only.plan {
                    sql.push(" AND x.plan_id = ").push_bind(plan);
                }
                if let Some(providers) = &self.only.providers {
                    sql.push(" AND x.provider_account_id = ANY(").push_bind(providers.clone()).push(")");
                }
                match word {
                    None => {}
                    Some((true, w)) => {
                        sql.push(" AND abs(x.amount_minor) = ").push_bind(w.amount);
                    }
                    Some((false, w)) if view == "money_line" => {
                        sql.push(format!(" AND x.id = ANY(ARRAY(SELECT e.id FROM billing.ledger_txn t JOIN billing.ledger_entry e ON e.txn_id = t.id WHERE t.kind = '{kind}' AND t.source_id = ANY("))
                            .push_bind(w.sources.clone());
                        sql.push(format!(") UNION SELECT id FROM billing.ledger_entry WHERE ledger_code = '{code}' AND kind = '{kind}' AND account_id = ANY("))
                            .push_bind(w.accounts.clone());
                        sql.push(")))");
                    }
                    Some((false, w)) => {
                        sql.push(" AND (x.source_id = ANY(")
                            .push_bind(w.sources.clone())
                            .push(") OR x.account_id = ANY(")
                            .push_bind(w.accounts.clone())
                            .push("))");
                    }
                }
                for w in self.words.iter().skip(1) {
                    sql.push(" AND (abs(x.amount_minor) = ").push_bind(w.amount);
                    sql.push(" OR x.source_id = ANY(").push_bind(w.sources.clone()).push(") OR x.account_id = ANY(").push_bind(w.accounts.clone()).push("))");
                }
                if let Some((day, id)) = page.after {
                    sql.push(" AND (x.day, x.id) < (").push_bind(day).push(", ").push_bind(id).push(")");
                }
                sql.push(" ORDER BY x.day DESC, x.id DESC LIMIT ").push_bind(page.limit).push(")");
            }
        }
        if !any {
            sql.push("SELECT NULL::uuid AS id, NULL::date AS day, 0::bigint AS amount_minor WHERE false");
        }
        sql.push(") x");
        sql
    }

    async fn page(&self, db: &mut PgConnection, page: &Page) -> Result<Vec<Row>> {
        if self.words.first().is_some_and(|w| w.amount.is_none() && w.sources.is_empty() && w.accounts.is_empty()) {
            return Ok(vec![]);
        }
        let sign = if self.n.other_side { "-" } else { "" };
        let what = format!(
            "x.id, x.day, x.club_id, x.kind, x.source_id, x.payment_id, x.account_id, x.way, NULL::text AS detail, NULL::text AS reference, {sign}x.amount_minor AS amount_minor"
        );
        Ok(self.sql(&what, page).push(" ORDER BY x.day DESC, x.id DESC LIMIT ").push_bind(page.limit).build_query_as().fetch_all(db).await?)
    }

    /// How many a search has found, and what they come to.
    async fn counted(&self, db: &mut PgConnection) -> Result<(i64, i64)> {
        if self.words.first().is_some_and(|w| w.amount.is_none() && w.sources.is_empty() && w.accounts.is_empty()) {
            return Ok((0, 0));
        }
        let sum = if self.n.other_side { "-sum(x.amount_minor)" } else { "sum(x.amount_minor)" };
        Ok(self.sql(&format!("count(*), coalesce({sum}, 0)::bigint"), &Page { after: None, limit: COUNTED + 1 }).build_query_as().fetch_one(db).await?)
    }
}

/// Who owes something at the end of a day. Nobody is counted, since that would mean adding up every payer there is.
async fn owed(db: &mut PgConnection, a: &About, to: NaiveDate, words: &[Word], page: &Page) -> Result<Vec<Row>> {
    let mut only: Option<HashSet<Uuid>> = None;
    for w in words {
        let mut its: HashSet<Uuid> = w.accounts.iter().copied().collect();
        its.extend(
            sqlx::query_scalar::<_, Uuid>(
                "SELECT account_id FROM billing.payment WHERE id = ANY($1) UNION SELECT account_id FROM billing.invoice WHERE id = ANY($1)",
            )
            .bind(&w.sources)
            .fetch_all(&mut *db)
            .await?,
        );
        only = Some(only.map_or(its.clone(), |o| o.intersection(&its).copied().collect()));
    }
    let only: Option<Vec<Uuid>> = only.map(|o| o.into_iter().collect());
    let its = "FROM billing.ledger_entry l WHERE l.account_id = a.id AND l.ledger_code = 'receivable' AND l.entry_date <= $3 AND (l.created_at AT TIME ZONE c.time_zone)::date <= $4";
    let sql = format!(
        "SELECT a.id, coalesce(s.since, $3) AS day, a.club_id, 'owed' AS kind, NULL::uuid AS source_id, NULL::uuid AS payment_id, a.id AS account_id, NULL::text AS way, NULL::text AS detail,
           NULL::text AS reference, a.amount_minor
         FROM (SELECT a.id, a.club_id, o.amount_minor FROM billing.account a JOIN platform.club c ON c.id = a.club_id
             CROSS JOIN LATERAL (SELECT sum(l.amount_minor)::bigint AS amount_minor {its}) o
             WHERE a.club_id = ANY($1) AND a.currency = $2 AND ($5::uuid[] IS NULL OR a.id = ANY($5)) AND ($6::uuid IS NULL OR a.id > $6) AND o.amount_minor <> 0
             ORDER BY a.id LIMIT $7) a JOIN platform.club c ON c.id = a.club_id
         CROSS JOIN LATERAL (SELECT min(day) AS since FROM (SELECT day, max(day) FILTER (WHERE owes <= 0) OVER () AS clear
             FROM (SELECT l.entry_date AS day, sum(sum(l.amount_minor)) OVER (ORDER BY l.entry_date) AS owes {its} GROUP BY l.entry_date) d) d WHERE clear IS NULL OR day > clear) s
         ORDER BY a.id"
    );
    Ok(sqlx::query_as(fixed(sql))
        .bind(&a.clubs)
        .bind(&a.currency)
        .bind(to)
        .bind(a.as_of)
        .bind(only)
        .bind(page.after.map(|p| p.1))
        .bind(page.limit)
        .fetch_all(db)
        .await?)
}

/// Money that was taken and is in no payout and no deposit at the end of `$3`, by the books. What came after that day is taken
/// away from what stands there now.
const WAITING: &str = "WITH after AS MATERIALIZED (
       SELECT DISTINCT e.kind, t.source_id FROM billing.ledger_entry e JOIN billing.ledger_txn t ON t.id = e.txn_id
       WHERE e.entry_date > $3 AND e.about_club_id = ANY($1) AND ((e.kind IN ('payout', 'deposit') AND e.ledger_code IN ('bank', 'clearing', 'unmatched', 'undeposited'))
         OR (e.kind IN ('payout_line', 'payout_line_found', 'payment') AND e.ledger_code = 'unmatched'))),
     late AS MATERIALIZED (SELECT source_id FROM after WHERE kind = 'payout'),
     found AS MATERIALIZED (SELECT source_id FROM after WHERE kind = 'payout_line_found'),
     maybe AS (
       SELECT payment_id FROM billing.not_banked WHERE club_id = ANY($1)
       UNION SELECT coalesce(l.payment_id, r.payment_id) FROM billing.payout_line l LEFT JOIN billing.refund r ON r.id = l.refund_id
         WHERE l.payout_id IN (SELECT source_id FROM late) OR l.id IN (SELECT source_id FROM found)
       UNION SELECT payment_id FROM billing.deposit_payment WHERE deposit_id IN (SELECT source_id FROM after WHERE kind = 'deposit')
       UNION SELECT r.payment_id FROM billing.refund r WHERE NOT EXISTS (SELECT 1 FROM billing.payout_line WHERE refund_id = r.id)
       UNION SELECT payment_id FROM billing.dispute)
     SELECT p.id, b.day, p.club_id, 'payment' AS kind, p.id AS source_id, p.id AS payment_id, p.account_id, p.how AS way,
       CASE WHEN p.how IN ('card', 'bank') THEN 'clearing' ELSE 'undeposited' END AS detail, NULL::text AS reference, (b.amount - o.amount)::bigint AS amount_minor
     FROM maybe JOIN billing.payment p ON p.id = maybe.payment_id JOIN platform.club c ON c.id = p.club_id
     CROSS JOIN LATERAL (SELECT sum(e.amount_minor) AS amount, min(e.entry_date) AS day
       FROM (SELECT 'payment' AS kind, p.id AS source UNION ALL SELECT k, r.id FROM billing.refund r, unnest(ARRAY['refund', 'refund_returned']) k WHERE r.payment_id = p.id
         UNION ALL SELECT k, d.id FROM billing.dispute d, unnest(ARRAY['dispute_open', 'dispute_won', 'there_after_all']) k WHERE d.payment_id = p.id) s
       JOIN billing.ledger_txn t ON t.kind = s.kind AND t.source_id = s.source JOIN billing.ledger_entry e ON e.txn_id = t.id
       WHERE e.ledger_code IN ('clearing', 'undeposited') AND e.entry_date <= $4 AND (e.created_at AT TIME ZONE c.time_zone)::date <= $5) b
     CROSS JOIN LATERAL (SELECT CASE
         WHEN EXISTS (SELECT 1 FROM billing.deposit_payment WHERE payment_id = p.id AND deposit_id NOT IN (SELECT source_id FROM after WHERE kind = 'deposit')) THEN b.amount
         WHEN p.how IN ('card', 'bank') THEN (SELECT coalesce(sum(l.gross_minor - l.unmatched_minor), 0) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id
           WHERE l.id = ANY(ARRAY(SELECT id FROM billing.payout_line WHERE payment_id = p.id UNION SELECT x.id FROM billing.payout_line x JOIN billing.refund r ON x.refund_id = r.id WHERE r.payment_id = p.id
               UNION SELECT x.id FROM billing.dispute d JOIN billing.payout_line x ON x.kind = 'dispute' AND x.provider_ref IN (d.provider_ref, 'capture:' || nullif(split_part(d.provider_ref, 'returned:', 2), '')) WHERE d.payment_id = p.id))
             AND o.provider_account_id = p.provider_account_id AND l.payout_id NOT IN (SELECT source_id FROM late) AND l.id NOT IN (SELECT source_id FROM found))
         ELSE 0 END AS amount) o
     WHERE p.club_id = ANY($1) AND p.currency = $2 AND ($6::uuid[] IS NULL OR p.provider_account_id = ANY($6)) AND b.amount <> o.amount
   UNION ALL
     SELECT l.id, (o.created_at AT TIME ZONE c.time_zone)::date, v.club_id, 'payout_line', o.id, NULL, NULL, NULL, 'unmatched', coalesce(l.provider_ref, o.provider_ref),
       -(CASE WHEN l.id IN (SELECT source_id FROM found) THEN l.gross_minor ELSE l.unmatched_minor END)
     FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id JOIN platform.club c ON c.id = v.club_id
     WHERE ((l.problem IS NOT NULL AND l.settled_by IS NULL) OR l.id IN (SELECT source_id FROM after WHERE kind IN ('payout_line', 'payout_line_found')))
       AND v.club_id = ANY($1) AND o.currency = $2 AND ($6::uuid[] IS NULL OR v.id = ANY($6)) AND o.id NOT IN (SELECT source_id FROM late)
       AND CASE WHEN l.id IN (SELECT source_id FROM found) THEN l.gross_minor ELSE l.unmatched_minor END <> 0
   UNION ALL
     SELECT d.id, (d.created_at AT TIME ZONE c.time_zone)::date, d.club_id, 'deposit', d.id, NULL, NULL, d.kind, 'unmatched', d.reference, -d.amount_minor
     FROM billing.deposit d JOIN platform.club c ON c.id = d.club_id
     WHERE (d.state = 'waiting' OR d.id IN (SELECT x.deposit_id FROM billing.deposit_payment x JOIN after ON after.kind = 'payment' AND after.source_id = x.payment_id))
       AND d.club_id = ANY($1) AND d.currency = $2 AND $6::uuid[] IS NULL AND d.id NOT IN (SELECT source_id FROM after WHERE kind = 'deposit')";

const DESK: &[&str] = &["desk_sale", "desk_return", "drawer_count"];

/// What is on its way at the end of a day, by payment.
async fn held(db: &mut PgConnection, a: &About, to: NaiveDate, code: Option<&str>, providers: &Option<Vec<Uuid>>) -> Result<Vec<Row>> {
    let mut rows: Vec<Row> =
        sqlx::query_as(WAITING).bind(&a.clubs).bind(&a.currency).bind(to.min(a.as_of)).bind(to).bind(a.as_of).bind(providers).fetch_all(&mut *db).await?;
    let only = Only { providers: providers.clone(), ..Only::default() };
    let sums = sums_of(db, a, "club_id::text", EVER, to, a.as_of, &only).await?;
    let mut left: BTreeMap<(Uuid, &str), (i64, i64)> = BTreeMap::new();
    for s in &sums {
        let (Some(club), Some(code)) = (s.key.as_deref().and_then(|k| k.parse().ok()), HELD.iter().find(|c| **c == s.code)) else { continue };
        let its = left.entry((club, code)).or_default();
        if DESK.contains(&s.kind.as_str()) { its.0 += s.amount } else { its.1 += s.amount }
    }
    for r in &rows {
        if let Some(code) = HELD.iter().find(|c| Some(**c) == r.detail.as_deref()) {
            left.entry((r.club_id, code)).or_default().1 -= r.amount_minor;
        }
    }
    for (n, ((club_id, code), (desk, rest))) in left.into_iter().enumerate() {
        for (kind, amount_minor) in [("desk", desk), ("rest", rest)] {
            if amount_minor != 0 {
                let id = Uuid::from_u128(club_id.as_u128() ^ (2 * n as u128 + u128::from(kind == "rest") + 1));
                let way = (kind == "desk").then(|| "desk".to_string());
                rows.push(Row {
                    id,
                    day: to,
                    club_id,
                    kind: kind.into(),
                    source_id: None,
                    payment_id: None,
                    account_id: None,
                    way,
                    detail: Some(code.into()),
                    reference: None,
                    amount_minor,
                });
            }
        }
    }
    rows.retain(|r| code.is_none() || r.detail.as_deref() == code);
    for r in &mut rows {
        r.detail = None;
    }
    Ok(rows)
}

/// Leaves what a search asks for, the newest first.
fn searched(mut rows: Vec<Row>, words: &[Word], way: Option<&str>) -> Vec<Row> {
    let sets: Vec<(HashSet<Uuid>, HashSet<Uuid>)> = words.iter().map(|w| (w.accounts.iter().copied().collect(), w.sources.iter().copied().collect())).collect();
    rows.retain(|r| (way.is_none() || r.way.as_deref() == way) && words.iter().zip(&sets).all(|(w, (accounts, sources))| w.fits(r, accounts, sources)));
    rows.sort_unstable_by_key(|r| std::cmp::Reverse((r.day, r.id)));
    rows
}

#[derive(FromRow)]
struct Named {
    club: String,
    account_id: Option<Uuid>,
    person_id: Option<Uuid>,
    payer: Option<String>,
    invoice: Option<String>,
    reference: Option<String>,
}

/// Adds the names and numbers to one page of rows.
async fn named(db: &mut PgConnection, rows: Vec<Row>) -> Result<Vec<MoneyLine>> {
    let sql = format!(
        "SELECT c.name AS club, a.id AS account_id, a.person_id, {PAYER} AS payer, i.prefix || lpad(i.number::text, 5, '0') AS invoice,
           CASE WHEN x.kind LIKE 'refund%' THEN coalesce((SELECT provider_ref FROM billing.refund WHERE id = x.source_id), p.provider_ref, p.reference)
             WHEN x.kind LIKE 'dispute%' THEN coalesce((SELECT provider_ref FROM billing.dispute WHERE id = x.source_id), p.provider_ref)
             WHEN x.kind = 'payout' THEN (SELECT provider_ref FROM billing.payout WHERE id = x.source_id)
             WHEN x.kind = 'deposit' THEN (SELECT reference FROM billing.deposit WHERE id = x.source_id)
             WHEN x.kind IN ('payout_line', 'payout_line_found') THEN (SELECT provider_ref FROM billing.payout_line WHERE id = x.source_id)
             ELSE coalesce(p.provider_ref, p.reference) END AS reference
         FROM unnest($1::uuid[], $2::text[], $3::uuid[], $4::uuid[], $5::uuid[]) WITH ORDINALITY x(club_id, kind, source_id, payment_id, account_id, n)
         JOIN platform.club c ON c.id = x.club_id LEFT JOIN billing.payment p ON p.id = x.payment_id
         LEFT JOIN billing.invoice i ON i.id = coalesce((SELECT id FROM billing.invoice WHERE id = x.source_id), p.invoice_id,
           (SELECT invoice_id FROM billing.settlement WHERE source_id = coalesce(p.id, x.source_id) AND amount_minor > 0 ORDER BY created_at, id LIMIT 1))
         LEFT JOIN billing.account a ON a.id = coalesce(x.account_id, p.account_id, i.account_id) ORDER BY x.n"
    );
    let named: Vec<Named> = sqlx::query_as(fixed(sql))
        .bind(rows.iter().map(|r| r.club_id).collect::<Vec<_>>())
        .bind(rows.iter().map(|r| r.kind.clone()).collect::<Vec<_>>())
        .bind(rows.iter().map(|r| r.source_id).collect::<Vec<_>>())
        .bind(rows.iter().map(|r| r.payment_id).collect::<Vec<_>>())
        .bind(rows.iter().map(|r| r.account_id).collect::<Vec<_>>())
        .fetch_all(db)
        .await?;
    let lines = rows.into_iter().zip(named).map(|(r, n)| MoneyLine {
        id: r.id,
        day: r.day,
        club_id: r.club_id,
        club: n.club,
        kind: r.kind,
        source_id: r.source_id,
        payment_id: r.payment_id,
        account_id: n.account_id,
        person_id: n.person_id,
        payer: n.payer,
        way: r.way,
        detail: r.detail,
        invoice: n.invoice,
        reference: r.reference.or(n.reference),
        amount_minor: r.amount_minor,
    });
    Ok(lines.collect())
}

/// The rows a number is made of, the newest first. They come to the number, to the cent.
#[utoipa::path(get, path = "/v1/money/lines", operation_id = "listMoneyLines", tag = "Billing", params(MoneyFind, MoneyLinesFind),
    responses((status = 200, body = MoneyLines), (status = 422, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<MoneyFind>, Query(find): Query<MoneyLinesFind>) -> Result<Json<MoneyLines>> {
    caller.need_any(&["billing.read"])?;
    let number = find.number.as_str();
    let known = NUMBERS.iter().find(|n| n.name == number);
    if known.is_none() && !["owed", "held", "failed"].contains(&number) {
        return Err(Error::invalid("number", "There is no number of this name."));
    }
    if number != "failed" && (find.cause.is_some() || find.saved.is_some()) {
        return Err(Error::invalid("cause", "Only payments that failed have a reason."));
    }
    if find.code.as_deref().is_some_and(|c| number != "held" || !HELD.contains(&c)) {
        return Err(Error::invalid("code", "Choose clearing, undeposited or unmatched for money on its way."));
    }
    if number == "owed" && (find.way.is_some() || find.provider.is_some() || find.plan_id.is_some()) {
        return Err(Error::invalid("way", "What is owed has no way of paying, no provider and no plan."));
    }
    if find.plan_id.is_some() && (find.way.is_some() || find.provider.is_some()) {
        return Err(Error::invalid("way", "A plan has no way of paying and no provider."));
    }
    let limit = find.limit.unwrap_or(50).clamp(1, 200);
    let after: Option<(NaiveDate, Uuid)> = match &find.after {
        None => None,
        Some(a) => Some(
            a.split_once('_')
                .and_then(|(day, id)| Some((day.parse().ok()?, id.parse().ok()?)))
                .ok_or_else(|| Error::invalid("after", "Load the list again."))?,
        ),
    };
    let page = Page { after, limit: limit + 1 };
    let mut tx = read_only(&app).await?;
    let a = about(&mut tx, &caller, &q).await?;
    let words = words(&mut tx, &a.clubs, find.search.as_deref().unwrap_or_default()).await?;
    if number == "owed" && words.iter().any(|w| w.accounts.is_empty() && w.sources.is_empty() && w.amount.is_some()) {
        return Err(Error::invalid("search", "Find what is owed by payer, invoice or reference."));
    }
    let providers: Option<Vec<Uuid>> = match &find.provider {
        None => None,
        Some(p) => Some(
            sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE provider = $1 AND club_id = ANY($2)")
                .bind(p)
                .bind(&a.clubs)
                .fetch_all(&mut *tx)
                .await?,
        ),
    };
    let only = Only { way: find.way.clone(), plan: find.plan_id, providers };
    let (mut rows, lines, amount_minor) = match known {
        Some(n) => {
            let its = Lines { a: &a, from: q.from, to: q.to, n, only: &only, words: &words };
            let rows = its.page(&mut tx, &page).await?;
            let (amount, lines) = if words.is_empty() {
                of(n, &sums_of(&mut tx, &a, "NULL::text", q.from, q.to, a.as_of, &only).await?)
            } else {
                let (lines, amount) = its.counted(&mut tx).await?;
                (amount, lines)
            };
            (rows, Some(lines), amount)
        }
        None if number == "owed" => {
            let rows = owed(&mut tx, &a, q.to, &words, &page).await?;
            let amount = if words.is_empty() {
                on(OWED, &sums_of(&mut tx, &a, "NULL::text", EVER, q.to, a.as_of, &only).await?)
            } else {
                let all = Page { after: None, limit: COUNTED + 1 };
                owed(&mut tx, &a, q.to, &words, &all).await?.iter().map(|r| r.amount_minor).sum()
            };
            (rows, None, amount)
        }
        None => {
            let all = if number == "held" {
                held(&mut tx, &a, q.to, find.code.as_deref(), &only.providers).await?
            } else {
                let its = declined(&mut tx, &a, q.from, q.to, a.as_of).await?;
                its.into_iter()
                    .filter(|d| find.saved.is_none_or(|s| s == d.saved) && find.cause.as_ref().is_none_or(|c| *c == d.why()))
                    .filter(|d| only.providers.as_ref().is_none_or(|p| d.provider_account_id.is_some_and(|its| p.contains(&its))))
                    .map(|d| Row {
                        id: d.id,
                        day: d.day,
                        club_id: d.club_id,
                        kind: "declined".into(),
                        source_id: d.invoice_id,
                        payment_id: Some(d.id),
                        account_id: Some(d.account_id),
                        detail: Some(d.why()),
                        way: Some(d.how),
                        reference: None,
                        amount_minor: d.amount_minor,
                    })
                    .collect()
            };
            let mut all = searched(all, &words, find.way.as_deref());
            let (lines, amount) = (all.len() as i64, all.iter().map(|r| r.amount_minor).sum());
            all.retain(|r| page.after.is_none_or(|after| (r.day, r.id) < after));
            all.truncate(page.limit as usize);
            (all, Some(lines), amount)
        }
    };
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = rows.last().filter(|_| more).map(|r| format!("{}_{}", r.day, r.id));
    let at_least = !words.is_empty() && known.is_some() && lines.is_some_and(|l| l > COUNTED);
    let rows = named(&mut tx, rows).await?;
    Ok(Json(MoneyLines {
        rows,
        next,
        lines: lines.map(|l| if at_least { COUNTED } else { l }),
        at_least,
        amount_minor: (!at_least).then_some(amount_minor),
        currency: a.currency,
    }))
}
