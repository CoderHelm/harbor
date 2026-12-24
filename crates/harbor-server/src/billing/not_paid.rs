//! Payments that were declined, why, and which of them were paid later after all.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Query, State};
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::failures;
use super::money::{About, MoneyFind, about, before, read_only};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Problem, Result};

/// Declined payments of some days. A bill that was tried three times is three tries and one bill.
#[derive(Serialize, Default, ToSchema, Debug)]
pub struct NotPaid {
    pub tries: i64,
    pub bills: i64,
    /// What the first try of each bill asked for.
    pub bills_minor: i64,
    /// Bills whose money came later and stayed, until `as_of`.
    pub saved: i64,
    pub saved_minor: i64,
}

#[derive(Serialize, ToSchema, Debug)]
pub struct NotPaidWhy {
    /// Why the first try did not work, such as `no_money`, `expired` or `unknown`.
    pub cause: String,
    #[serde(flatten)]
    pub now: NotPaid,
    pub before: NotPaid,
}

#[derive(Serialize, ToSchema, Debug)]
pub struct MoneyNotPaid {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub before_from: NaiveDate,
    pub before_to: NaiveDate,
    pub as_of: NaiveDate,
    pub currency: String,
    pub total: NotPaid,
    pub before: NotPaid,
    pub why: Vec<NotPaidWhy>,
    /// Payments of these days that never reached the provider. They are in none of the sums.
    pub never_sent: i64,
    /// Declines that were paid later are known since this day. Before it, those are missing here.
    pub complete_since: Option<NaiveDate>,
}

/// One bill, or one payment without a bill, that was declined at least once.
#[derive(FromRow)]
pub(super) struct Declined {
    /// The first try of these days.
    pub(super) id: Uuid,
    pub(super) day: NaiveDate,
    pub(super) club_id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) invoice_id: Option<Uuid>,
    pub(super) provider_account_id: Option<Uuid>,
    pub(super) how: String,
    cause: Option<String>,
    code: Option<String>,
    pub(super) amount_minor: i64,
    tries: i64,
    pub(super) saved: bool,
}

/// The bills that were declined in some days, and whether they had been paid by `as_of`.
pub(super) async fn declined(db: &mut PgConnection, a: &About, from: NaiveDate, to: NaiveDate, as_of: NaiveDate) -> Result<Vec<Declined>> {
    Ok(sqlx::query_as(
        "WITH said AS (
           SELECT p.id, p.club_id, p.account_id, p.provider_account_id, p.how, p.amount_minor, f.cause, s.decline_code AS code, s.said_at, c.time_zone, p.invoice_id, coalesce(p.retry_of, p.id) AS first,
             coalesce(p.invoice_id, p.retry_of, p.id) AS bill
           FROM billing.payment_said s JOIN billing.payment p ON p.id = s.payment_id JOIN platform.club c ON c.id = p.club_id
           LEFT JOIN billing.payment_failure f ON f.payment_id = p.id AND f.kind = 'declined'
           WHERE s.state = 'declined' AND s.said_at >= $3::date - 1 AND s.said_at < $4::date + 2 AND (s.said_at AT TIME ZONE c.time_zone)::date BETWEEN $3 AND $4
             AND p.club_id = ANY($1) AND p.currency = $2 AND p.cause <> 'history'),
         bills AS (SELECT DISTINCT ON (bill) *, count(id) OVER (PARTITION BY bill) AS tries FROM (SELECT DISTINCT ON (id) * FROM said ORDER BY id, said_at) x ORDER BY bill, said_at, id)
         SELECT b.id, (b.said_at AT TIME ZONE b.time_zone)::date AS day, b.club_id, b.account_id, b.invoice_id, b.provider_account_id, b.how, b.cause, b.code, b.amount_minor, b.tries, EXISTS (
             SELECT 1 FROM billing.payment q WHERE q.state = 'paid' AND (q.settled_at AT TIME ZONE b.time_zone)::date <= $5
               AND (q.id = b.first OR q.retry_of = b.first OR q.id IN (SELECT source_id FROM billing.settlement WHERE invoice_id = b.invoice_id AND kind = 'payment' AND created_at >= b.said_at))
               AND NOT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = q.id AND state = 'lost')) AS saved
         FROM bills b",
    )
    .bind(&a.clubs)
    .bind(&a.currency)
    .bind(from)
    .bind(to)
    .bind(as_of)
    .fetch_all(db)
    .await?)
}

impl NotPaid {
    fn add(&mut self, d: &Declined) {
        self.tries += d.tries;
        self.bills += 1;
        self.bills_minor += d.amount_minor;
        if d.saved {
            self.saved += 1;
            self.saved_minor += d.amount_minor;
        }
    }
}

impl Declined {
    /// A decline at a card reader has its code only.
    pub(super) fn why(&self) -> String {
        self.cause.clone().unwrap_or_else(|| failures::why("declined", &self.how, self.code.as_deref().unwrap_or("unknown")).name().into())
    }
}

/// Why payments did not go through in some days, and how much of it was paid later.
#[utoipa::path(get, path = "/v1/money/not-paid", operation_id = "readNotPaid", tag = "Billing", params(MoneyFind),
    responses((status = 200, body = MoneyNotPaid), (status = 422, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<MoneyFind>) -> Result<Json<MoneyNotPaid>> {
    let mut tx = read_only(&app).await?;
    let a = about(&mut tx, &caller, &q).await?;
    let (before_from, before_to) = before(q.from, q.to);
    let now = declined(&mut tx, &a, q.from, q.to, a.as_of).await?;
    // The time before had as many days to be paid later as this one has had.
    let then = declined(&mut tx, &a, before_from, before_to, before_to + (a.as_of - q.to).max(chrono::TimeDelta::zero())).await?;
    let never_sent = sqlx::query_scalar(
        "SELECT count(*) FROM billing.payment p JOIN platform.club c ON c.id = p.club_id WHERE p.state = 'missed' AND p.club_id = ANY($1) AND p.currency = $2
           AND (p.created_at AT TIME ZONE c.time_zone)::date BETWEEN $3 AND $4",
    )
    .bind(&a.clubs)
    .bind(&a.currency)
    .bind(q.from)
    .bind(q.to)
    .fetch_one(&mut *tx)
    .await?;
    // Only what was known at the time was written down for payments older than this.
    let complete_since =
        sqlx::query_scalar("SELECT max((said_at AT TIME ZONE 'UTC')::date) FROM billing.payment_said WHERE NOT seen").fetch_one(&mut *tx).await?;
    drop(tx);
    let (mut total, mut before, mut why) = (NotPaid::default(), NotPaid::default(), BTreeMap::<String, (NotPaid, NotPaid)>::new());
    for d in &now {
        total.add(d);
        why.entry(d.why()).or_default().0.add(d);
    }
    for d in &then {
        before.add(d);
        why.entry(d.why()).or_default().1.add(d);
    }
    let mut why: Vec<NotPaidWhy> = why.into_iter().map(|(cause, (now, before))| NotPaidWhy { cause, now, before }).collect();
    why.sort_by_key(|w| std::cmp::Reverse((w.now.bills_minor, w.before.bills_minor)));
    Ok(Json(MoneyNotPaid {
        from: q.from,
        to: q.to,
        before_from,
        before_to,
        as_of: a.as_of,
        currency: a.currency,
        total,
        before,
        why,
        never_sent,
        complete_since,
    }))
}
