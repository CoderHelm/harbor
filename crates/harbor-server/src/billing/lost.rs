//! What was paid between the backup and the restore. Harbor's own files name every payment that was asked for, and a provider
//! that can list its payments says what became of them. What nobody can say waits for a person, and holds back only its payer.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::invoices;
use super::ledger::PAYER;
use super::on_record::{self, Asked};
use super::pay_links;
use super::payments::{self, Heard, Taken};
use super::provider::{self, Answer as Said, Found, Outcome, Since, What};
use super::put_back::watched;
use crate::app::{App, Job, Work};
use crate::auth::Caller;
use crate::change::{Answer, Sent, audit, begin_change};
use crate::error::{Error, Problem, Result};

/// A payment can be started before the newest one in the database and written down after it.
const EARLIER: Duration = Duration::days(1);
/// A question without an answer is asked again after this long.
const NO_ANSWER: Duration = Duration::minutes(10);
/// A charge that left can still arrive at the provider for this long, and a page can be paid for a day.
const ARRIVES: Duration = Duration::hours(1);
const PAGE_ENDS: Duration = Duration::hours(25);
/// What could not be read is read again after this long.
const AGAIN: Duration = Duration::minutes(1);

#[derive(FromRow)]
struct Open {
    id: Uuid,
    why: String,
    found_at: DateTime<Utc>,
    knows_until: Option<DateTime<Utc>>,
    files_read_at: Option<DateTime<Utc>>,
}

/// Works on the list after a restore until all of it is known or waits for a person.
pub async fn gather(app: &App) -> Result<()> {
    if !watched(app) {
        return Ok(());
    }
    let open: Option<Open> = sqlx::query_as(
        "SELECT id, why, found_at, knows_until, files_read_at FROM billing.put_back b
         WHERE resumed_at IS NULL OR EXISTS (SELECT 1 FROM billing.lost_payment l WHERE l.put_back_id = b.id AND l.state IN ('not_known', 'paid')) ORDER BY found_at DESC LIMIT 1",
    )
    .fetch_optional(&app.pool)
    .await?;
    let Some(open) = open else { return Ok(()) };
    if open.files_read_at.is_none() {
        let read = read_files(app, &open).await;
        if let Err(e) = &read {
            tracing::error!(error = %e, "the files that name payments from before the restore could not be read");
            sqlx::query("UPDATE billing.put_back SET files_failure = 'Harbor could not read its own list of payments.' WHERE id = $1")
                .bind(open.id)
                .execute(&app.pool)
                .await?;
        }
        read?;
    }
    write_down(app).await?;
    ask_providers(app, &open).await
}

async fn read_files(app: &App, open: &Open) -> Result<()> {
    let today = Utc::now();
    let oldest = today - Duration::days(on_record::DAYS);
    let since = open.knows_until.map_or(oldest, |t| (t - EARLIER).max(oldest));
    let mut lost: HashMap<Uuid, (Uuid, Asked)> = on_record::batches(app, since.date_naive()).await?.into_iter().map(|(club, a)| (a.id, (club, a))).collect();
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club ORDER BY id").fetch_all(&app.pool).await?;
    let newest: Vec<(Uuid, Option<Vec<Asked>>)> = stream::iter(clubs)
        .map(|club| async move { Ok::<_, Error>((club, on_record::read_beside(app, club).await?)) })
        .buffer_unordered(8)
        .try_collect()
        .await?;
    lost.extend(newest.into_iter().flat_map(|(club, all)| all.unwrap_or_default().into_iter().map(move |a| (a.id, (club, a)))));
    let gone = on_record::files_are_gone(app).await?;
    let rows: Vec<Value> = lost.into_values().map(|(club, a)| Ok(json!({ "club": club, "asked": serde_json::to_value(a)? }))).collect::<Result<_>>()?;
    let mut tx = app.pool.begin().await?;
    for some in rows.chunks(1000) {
        sqlx::query(
            "INSERT INTO billing.lost_payment (id, put_back_id, club_id, payer, account_id, provider_account_id, provider, amount_minor, currency, asked_at, cause, asked)
             SELECT (a ->> 'id')::uuid, $1, (r ->> 'club')::uuid, (a ->> 'account_id')::uuid, (SELECT id FROM billing.account WHERE id = (a ->> 'account_id')::uuid),
               (SELECT id FROM billing.provider_account WHERE id = (a ->> 'provider_account_id')::uuid), a ->> 'provider', (a ->> 'amount_minor')::bigint, a ->> 'currency',
               (a ->> 'created_at')::timestamptz, a ->> 'cause', a
             FROM jsonb_array_elements($2) r, LATERAL (SELECT r -> 'asked') x (a)
             WHERE NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.id = (a ->> 'id')::uuid) ON CONFLICT (id) DO NOTHING",
        )
        .bind(open.id)
        .bind(Value::from(some))
        .execute(&mut *tx)
        .await?;
    }
    // A provider that is on and can list its payments lists them from any day on. For the others there are only the files.
    sqlx::query(
        "UPDATE billing.put_back SET files_read_at = now(), files_failure = NULL, complete_from = CASE WHEN EXISTS (
             SELECT 1 FROM billing.provider_account a WHERE (a.provider <> ALL($2) OR a.state <> 'on')
               AND (a.state = 'on' OR EXISTS (SELECT 1 FROM billing.payment p WHERE p.club_id = a.club_id AND p.provider_account_id = a.id AND p.created_at > $3))
           ) THEN CASE WHEN $4 THEN found_at ELSE greatest($3, (SELECT lists_since FROM billing.home)) END END WHERE id = $1",
    )
    .bind(open.id)
    .bind(provider::LISTS)
    .bind(oldest)
    .bind(gone || open.why == "elsewhere")
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Asks each account whose provider can list what it took. Clubs that share a key are asked for once.
async fn ask_providers(app: &App, open: &Open) -> Result<()> {
    sqlx::query(
        "INSERT INTO billing.put_back_list (put_back_id, provider_account_id, since, sign, sign_seen)
         SELECT DISTINCT ON (a.provider, CASE WHEN a.provider = 'demo' THEN a.id::text ELSE a.key_name END) $1, a.id, least($3, coalesce(s.created_at, $3)) - interval '1 day', s.id, a.provider = 'demo'
         FROM billing.provider_account a LEFT JOIN LATERAL (
           SELECT p.id, p.created_at FROM billing.payment p JOIN billing.provider_account b ON b.id = p.provider_account_id
           WHERE b.provider = a.provider AND (b.id = a.id OR (a.provider <> 'demo' AND b.key_name = a.key_name)) AND p.state = 'paid' AND p.provider_ref IS NOT NULL
             AND p.found_ref IS NULL AND p.cause <> 'history' AND p.created_at > now() - interval '60 days' ORDER BY p.created_at DESC LIMIT 1) s ON true
         WHERE a.provider = ANY($2) AND a.state = 'on'
         ORDER BY a.provider, CASE WHEN a.provider = 'demo' THEN a.id::text ELSE a.key_name END, a.id
         ON CONFLICT DO NOTHING",
    )
    .bind(open.id)
    .bind(provider::LISTS)
    .bind(open.knows_until.unwrap_or(open.found_at - Duration::days(on_record::DAYS)))
    .execute(&app.pool)
    .await?;
    // What was still on its way when the list was read is looked for once more.
    sqlx::query(
        "UPDATE billing.put_back_list l SET begun_at = now(), asked_at = NULL, after = NULL, sign_seen = a.provider = 'demo' FROM billing.provider_account a
         WHERE l.put_back_id = $1 AND a.id = l.provider_account_id AND l.read_at < now() - interval '1 hour' AND l.after IS NULL AND l.asked_at IS NOT NULL AND EXISTS (
           SELECT 1 FROM billing.lost_payment p JOIN billing.provider_account b ON b.id = p.provider_account_id
           WHERE (p.state = 'not_known' OR (p.state = 'paid' AND p.said ? 'pending')) AND b.provider = a.provider AND (b.id = a.id OR (a.provider <> 'demo' AND b.key_name = a.key_name)))",
    )
    .bind(open.id)
    .execute(&app.pool)
    .await?;
    let accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT provider_account_id FROM billing.put_back_list WHERE put_back_id = $1 AND (asked_at IS NULL OR (failure IS NOT NULL AND asked_at < $2)
           OR (asked_at < $3 AND (after IS NOT NULL OR coalesce(read_at, '-infinity') < begun_at))) ORDER BY 1",
    )
    .bind(open.id)
    .bind(Utc::now() - AGAIN)
    .bind(Utc::now() - NO_ANSWER)
    .fetch_all(&app.pool)
    .await?;
    for account in accounts {
        ask(app, open.id, account).await?;
    }
    Ok(())
}

async fn ask(app: &App, put_back: Uuid, account: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let (since, after): (DateTime<Utc>, Option<String>) = sqlx::query_as(
        "UPDATE billing.put_back_list SET asked_at = now(), failure = NULL WHERE put_back_id = $1 AND provider_account_id = $2 RETURNING since, after",
    )
    .bind(put_back)
    .bind(account)
    .fetch_one(&mut *tx)
    .await?;
    let asks = payments::provider_account(&mut tx, account).await?;
    let ask = payments::question(&mut tx, &asks, "since", put_back, What::Since(Since { since, after })).await?;
    tx.commit().await?;
    Box::pin(payments::send(app, ask)).await
}

/// Takes one piece of a provider's list, and asks for the next. Only what was read to its end counts as read.
pub(super) async fn heard(app: &App, h: &Heard, asked: &Since) -> Result<Taken> {
    let account = h.ask.provider_account;
    let (found, next, failure) = match &h.said {
        Said::Since { found, next } => (found.as_slice(), next.clone(), None),
        Said::Refused { why, .. } | Said::Unknown { why } => (&[][..], None, Some(why.clone())),
        _ => (&[][..], None, Some("The provider's answer did not match the request.".into())),
    };
    let mut tx = app.pool.begin().await?;
    let put_back: Option<Uuid> = sqlx::query_scalar(
        "SELECT l.put_back_id FROM billing.provider_ask q JOIN billing.put_back_list l ON l.put_back_id = q.subject_id AND l.provider_account_id = q.provider_account_id
         WHERE q.id = $1 AND q.answered_at IS NULL AND l.after IS NOT DISTINCT FROM $2 FOR UPDATE OF l",
    )
    .bind(h.ask.id)
    .bind(&asked.after)
    .fetch_optional(&mut *tx)
    .await?;
    sqlx::query("UPDATE billing.provider_ask SET answer = $2, note = $3, answered_at = now() WHERE id = $1 AND answered_at IS NULL")
        .bind(h.ask.id)
        .bind(if failure.is_none() { "since" } else { "unknown" })
        .bind(&failure)
        .execute(&mut *tx)
        .await?;
    // The same piece a second time, or one of a look that began anew.
    let Some(put_back) = put_back else {
        tx.commit().await?;
        return Ok(Taken::Recorded);
    };
    let same = payments::same_place(&mut tx, account).await?;
    take_down(&mut tx, put_back, &h.ask, &same, found).await?;
    let ids: Vec<Uuid> = found.iter().map(|f| f.reference).collect();
    let (begun, seen): (DateTime<Utc>, bool) = sqlx::query_as(
        "UPDATE billing.put_back_list SET failure = $3, after = CASE WHEN $3 IS NULL THEN $4 ELSE after END, sign_seen = sign_seen OR coalesce(sign = ANY($5), false)
         WHERE put_back_id = $1 AND provider_account_id = $2 RETURNING begun_at, sign IS NULL OR sign_seen",
    )
    .bind(put_back)
    .bind(account)
    .bind(&failure)
    .bind(&next)
    .bind(ids)
    .fetch_one(&mut *tx)
    .await?;
    if failure.is_none() && next.is_none() {
        let other = (!seen).then_some("The provider's list misses a payment that Harbor knows was made there. The key may belong to another account.");
        sqlx::query("UPDATE billing.put_back_list SET read_at = CASE WHEN $3::text IS NULL THEN now() ELSE read_at END, failure = $3 WHERE put_back_id = $1 AND provider_account_id = $2")
            .bind(put_back)
            .bind(account)
            .bind(other)
            .execute(&mut *tx)
            .await?;
        if other.is_none() {
            // What is not in the whole list, and can't arrive any more, was never taken. That the list is the right one has to be certain.
            sqlx::query(
                "UPDATE billing.lost_payment SET state = 'not_taken', answered_at = now() WHERE state = 'not_known' AND provider_ref IS NULL AND provider_account_id = ANY($1)
                   AND asked_at < $2 - CASE WHEN cause = 'link' THEN $3 ELSE $4 END
                   AND asked_at >= (SELECT since FROM billing.put_back_list WHERE put_back_id = $5 AND provider_account_id = $6 AND sign_seen)",
            )
            .bind(&same)
            .bind(begun)
            .bind(PAGE_ENDS)
            .bind(ARRIVES)
            .bind(put_back)
            .bind(account)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    write_down(app).await?;
    if failure.is_none() && next.is_some() {
        ask(app, put_back, account).await?;
    }
    Ok(Taken::Recorded)
}

/// Puts what a provider lists beside what the files say. What the database knows has its own ways.
async fn take_down(tx: &mut PgConnection, put_back: Uuid, ask: &provider::Ask, same: &[Uuid], found: &[Found]) -> Result<()> {
    let ids: Vec<Uuid> = found.iter().map(|f| f.reference).collect();
    let known: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.payment WHERE id = ANY($1)").bind(ids).fetch_all(&mut *tx).await?;
    for f in found.iter().filter(|f| !known.contains(&f.reference)) {
        match &f.outcome {
            Outcome::Paid { provider_ref, .. } | Outcome::Pending { provider_ref } => {
                let said = serde_json::to_value(&f.outcome)?;
                // The files came from another install, so the payer is known by what the provider calls them.
                let whose: Vec<(Uuid, Uuid, Uuid, Uuid)> = sqlx::query_as(
                    "SELECT DISTINCT ON (a.id) a.id, a.club_id, m.id, v.id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id
                       JOIN billing.provider_account v ON v.club_id = a.club_id AND v.id = ANY($1) AND v.provider = m.provider
                     WHERE m.payer_ref = $2 AND ($3::text IS NULL OR m.token_ref = $3) AND a.currency = $4 ORDER BY a.id, m.ended_at DESC NULLS FIRST, m.id LIMIT 2",
                )
                .bind(same)
                .bind(&f.payer)
                .bind(&f.token)
                .bind(&f.currency)
                .fetch_all(&mut *tx)
                .await?;
                let whose = if let [one] = whose.as_slice() { Some(*one) } else { None };
                let asked = whose.map(|(payer, _, method, at)| Asked {
                    id: f.reference,
                    at: f.created_at,
                    created_at: f.created_at,
                    account_id: payer,
                    invoice_id: None,
                    method_id: Some(method),
                    terminal_id: None,
                    provider_account_id: Some(at),
                    provider: Some(ask.provider.clone()),
                    how: f.kind.clone(),
                    amount_minor: f.amount_minor,
                    currency: f.currency.clone(),
                    cause: "staff".into(),
                });
                sqlx::query(
                    "INSERT INTO billing.lost_payment (id, put_back_id, club_id, payer, account_id, provider_account_id, provider, provider_ref, amount_minor, currency, asked_at, asked, said, state)
                     SELECT $1, $2, coalesce($3, v.club_id), $4, $4, v.id, v.provider, $5, $6, $7, $8, $9, $10, 'paid' FROM billing.provider_account v WHERE v.id = coalesce($11, $12)
                     ON CONFLICT (id) DO UPDATE SET state = 'paid', provider_ref = $5, said = $10, answered_at = NULL WHERE lost_payment.state IN ('not_known', 'not_taken', 'paid')",
                )
                .bind(f.reference)
                .bind(put_back)
                .bind(whose.map(|w| w.1))
                .bind(whose.map(|w| w.0))
                .bind(provider_ref)
                .bind(f.amount_minor)
                .bind(&f.currency)
                .bind(f.created_at)
                .bind(asked.map(serde_json::to_value).transpose()?)
                .bind(said)
                .bind(whose.map(|w| w.3))
                .bind(ask.provider_account)
                .execute(&mut *tx)
                .await?;
            }
            // A page lets the payer try again until it is over.
            _ => {
                sqlx::query(
                    "UPDATE billing.lost_payment SET state = CASE WHEN cause = 'link' AND asked_at > now() - $2 THEN state ELSE 'not_taken' END,
                       answered_at = CASE WHEN cause = 'link' AND asked_at > now() - $2 THEN NULL ELSE now() END WHERE id = $1 AND state = 'not_known'",
                )
                .bind(f.reference)
                .bind(PAGE_ENDS)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    Ok(())
}

/// Writes every lost payment down again that is known to be paid, one after the other. One that cannot be written waits for a person.
async fn write_down(app: &App) -> Result<()> {
    let paid: Vec<(Uuid, Uuid, Value)> = sqlx::query_as(
        "SELECT id, provider_account_id, said FROM billing.lost_payment WHERE state = 'paid' AND asked IS NOT NULL AND said IS NOT NULL AND account_id IS NOT NULL AND provider_account_id IS NOT NULL
         ORDER BY asked_at, id",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, account, said) in paid {
        let outcome: Outcome = serde_json::from_value(said)?;
        if let Err(e) = write_one(app, id, account, outcome).await {
            tracing::error!(payment = %id, error = %e, "a payment from before the restore could not be written down yet");
        }
    }
    // A notice may have come first, while nobody knew what it was about.
    let told: Vec<(Uuid, Uuid, Value)> = sqlx::query_as(
        "SELECT DISTINCT ON (l.id) l.id, n.provider_account_id, n.about -> 'charge' -> 'outcome' FROM billing.lost_payment l JOIN billing.provider_notice n ON (n.about #>> '{charge,reference}') = l.id::text
         WHERE l.state = 'not_known' AND l.account_id IS NOT NULL AND (n.about #> '{charge,outcome}') ?| ARRAY['paid', 'pending'] ORDER BY l.id, n.received_at DESC",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, account, said) in told {
        if let Err(e) = write_one(app, id, account, serde_json::from_value(said)?).await {
            tracing::error!(payment = %id, error = %e, "a payment from before the restore could not be written down yet");
        }
    }
    Ok(())
}

async fn write_one(app: &App, id: Uuid, account: Uuid, outcome: Outcome) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    if book(app, &mut tx, id, account, outcome).await? {
        tx.commit().await?;
        app.publish().await;
    }
    Ok(())
}

/// Writes a payment down again with what became of it, both or nothing. False when the database does not take it now.
async fn book(app: &App, tx: &mut PgConnection, id: Uuid, account: Uuid, outcome: Outcome) -> Result<bool> {
    let whose: Option<(Option<Uuid>, Option<String>)> =
        sqlx::query_as("SELECT account_id, cause FROM billing.lost_payment WHERE id = $1").bind(id).fetch_optional(&mut *tx).await?;
    let Some((Some(payer), cause)) = whose else { return Ok(false) };
    // A page says itself when a payment on it is certain.
    if cause.as_deref() == Some("link") && !matches!(outcome, Outcome::Paid { .. }) {
        return Ok(false);
    }
    invoices::hold(tx, payer).await?;
    let same = payments::same_place(tx, account).await?;
    on_record::bring_back(app, tx, &same, id).await?;
    let here: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.payment WHERE id = $1)").bind(id).fetch_one(&mut *tx).await?;
    if here {
        Box::pin(payments::charge_said(tx, id, &Said::Charge(outcome))).await?;
    }
    Ok(here)
}

/// Forgets files of batches that are older than any backup Harbor looks for.
pub async fn tidy(app: &App) -> Result<()> {
    on_record::forget_batches(app).await
}

/// How far the list is, and whether somebody can resume.
#[derive(FromRow)]
pub(super) struct Reads {
    files: bool,
    files_failure: Option<String>,
    reading: i64,
    failure: Option<String>,
    at: Option<String>,
    pub confirm: bool,
    pub complete_from: Option<DateTime<Utc>>,
}

impl Reads {
    pub fn complete(&self) -> bool {
        self.files && self.reading == 0
    }

    /// Why the list is not complete, in words for a person.
    pub fn trouble(&self) -> Option<String> {
        match (&self.files_failure, &self.failure) {
            (Some(why), _) if !self.files => Some(why.clone()),
            (_, Some(why)) => Some(format!("Harbor could not read the payments at {}: {why}", provider::name(self.at.as_deref().unwrap_or_default()))),
            _ => None,
        }
    }
}

pub(super) async fn reads(db: &mut PgConnection, put_back: Uuid) -> Result<Reads> {
    Ok(sqlx::query_as(
        "SELECT b.files_read_at IS NOT NULL AS files, b.files_failure, b.complete_from, b.complete_from IS NOT NULL AND b.complete_from > coalesce(b.knows_until, '-infinity') AS confirm,
           (SELECT count(*) FROM billing.put_back_list l JOIN billing.provider_account v ON v.id = l.provider_account_id WHERE l.put_back_id = b.id AND l.read_at IS NULL AND v.state = 'on')
             + (SELECT count(*) FROM billing.provider_account a WHERE a.provider = ANY($2) AND a.state = 'on' AND NOT EXISTS (
                 SELECT 1 FROM billing.put_back_list l JOIN billing.provider_account v ON v.id = l.provider_account_id
                 WHERE l.put_back_id = b.id AND v.provider = a.provider AND (v.id = a.id OR (a.provider <> 'demo' AND v.key_name = a.key_name)))) AS reading,
           f.failure, f.provider AS at
         FROM billing.put_back b LEFT JOIN LATERAL (SELECT l.failure, v.provider FROM billing.put_back_list l JOIN billing.provider_account v ON v.id = l.provider_account_id
           WHERE l.put_back_id = b.id AND l.read_at IS NULL AND l.failure IS NOT NULL AND v.state = 'on' ORDER BY v.id LIMIT 1) f ON true WHERE b.id = $1",
    )
    .bind(put_back)
    .bind(provider::LISTS)
    .fetch_one(db)
    .await?)
}

/// Works on the list right away where nothing else has to answer first, and lets the regular work do it elsewhere.
pub(super) async fn now(app: &App) -> Result<()> {
    if app.work == Work::Queue { app.start(Job::Follow).await } else { gather(app).await }
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct LostPayment {
    /// Harbor's own number for the payment, which the provider was given as its reference.
    pub id: Uuid,
    pub club_id: Uuid,
    /// The payer's account. Empty when they are not in the restored database.
    pub payer: Option<Uuid>,
    pub person_id: Option<Uuid>,
    /// Who pays. Empty when they are not in the restored database.
    pub name: Option<String>,
    pub amount_minor: i64,
    pub currency: String,
    pub asked_at: DateTime<Utc>,
    pub provider: Option<String>,
    pub provider_ref: Option<String>,
    /// `not_known` until somebody says what became of it, or `paid` when the provider says so and Harbor could not write it down.
    pub state: String,
    /// Harbor can't ask this provider, so a person has to look the payment up by its reference.
    pub look_up: bool,
}

/// The first of them, and how many there are, at the clubs the caller may see.
pub(super) async fn first(db: &mut PgConnection, clubs: &Option<Vec<Uuid>>) -> Result<(Vec<LostPayment>, i64)> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM billing.lost_payment l WHERE l.state IN ('not_known', 'paid') AND ($1::uuid[] IS NULL OR l.club_id = ANY($1))",
    )
    .bind(clubs)
    .fetch_one(&mut *db)
    .await?;
    let some = if total == 0 { Vec::new() } else { page(db, clubs, None, None).await? };
    Ok((some, total))
}

const PAGE: i64 = 100;

async fn page(db: &mut PgConnection, clubs: &Option<Vec<Uuid>>, club: Option<Uuid>, after: Option<Uuid>) -> Result<Vec<LostPayment>> {
    let sql = format!(
        "SELECT l.id, l.club_id, l.account_id AS payer, a.person_id, {PAYER} AS name, l.amount_minor, l.currency::text AS currency, l.asked_at, l.provider, l.provider_ref, l.state,
           l.provider IS NOT NULL AND l.provider <> ALL($1) AS look_up
         FROM billing.lost_payment l LEFT JOIN billing.account a ON a.id = l.account_id
         WHERE l.state IN ('not_known', 'paid') AND ($2::uuid[] IS NULL OR l.club_id = ANY($2)) AND ($3::uuid IS NULL OR l.club_id = $3) AND ($4::uuid IS NULL OR (l.asked_at, l.id) > (SELECT asked_at, id FROM billing.lost_payment WHERE id = $4)) ORDER BY l.asked_at, l.id LIMIT {PAGE}"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(provider::LISTS).bind(clubs).bind(club).bind(after).fetch_all(db).await?)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LostFind {
    pub club_id: Option<Uuid>,
    /// The id of the last one on the page before.
    pub after: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct LostPayments {
    pub payments: Vec<LostPayment>,
    /// Ask with this as `after` for the next page.
    pub next: Option<Uuid>,
}

/// Payments from before a restore that nobody can say anything about yet. Harbor charges their payers nothing by itself until somebody answers.
#[utoipa::path(get, path = "/v1/billing/put-back/payments", operation_id = "listLostPayments", tag = "Billing", params(LostFind), responses((status = 200, body = LostPayments)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<LostFind>) -> Result<Json<LostPayments>> {
    let clubs = caller.clubs("billing.read")?;
    let payments = page(&mut *app.pool.acquire().await?, &clubs, q.club_id, q.after).await?;
    let next = payments.last().filter(|_| payments.len() as i64 == PAGE).map(|p| p.id);
    Ok(Json(LostPayments { payments, next }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LostAnswer {
    /// `paid`, `not_taken`, or `settled` when it was sorted out another way.
    pub answer: String,
    /// How the provider calls the payment. Needed for `paid`.
    pub provider_ref: Option<String>,
    /// That somebody looked the payment up at the provider by its reference. Needed for `not_taken` when `look_up` is true.
    #[serde(default)]
    pub looked_up: bool,
    pub reason: String,
}

/// Say what became of a payment from before a restore. Only a person who just signed in can.
#[utoipa::path(post, path = "/v1/billing/put-back/payments/{id}", operation_id = "answerLostPayment", tag = "Billing", params(("id" = Uuid, Path)), request_body = LostAnswer,
    responses((status = 200, body = LostPayments), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn answer(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<LostAnswer>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let reason = body.reason.trim().to_owned();
    if reason.is_empty() {
        return Err(Error::invalid("reason", "Say how you know."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/put-back/payments/{id}"));
    let tx = &mut change.tx;
    type Row = (Uuid, Option<Uuid>, String, Option<String>, bool, i64, String, Option<Uuid>, bool);
    // Everybody else holds the payer first and then a payment.
    let payer: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT account_id FROM billing.lost_payment WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    if let Some(payer) = payer.flatten() {
        invoices::hold(tx, payer).await?;
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT club_id, account_id, state, provider, asked IS NOT NULL, amount_minor, currency::text, provider_account_id, provider IS NOT NULL AND provider <> ALL($2) FROM billing.lost_payment WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .bind(provider::LISTS)
    .fetch_optional(&mut **tx)
    .await?;
    let (club, payer, state, provider, asked, amount_minor, currency, at, look_up) = row.ok_or_else(|| Error::not_found("payment"))?;
    caller.need_of("billing.write", club, "payment")?;
    if !["not_known", "paid"].contains(&state.as_str()) {
        return Err(Error::conflict("This payment was answered already."));
    }
    let now = match body.answer.as_str() {
        "paid" => {
            let Some(provider_ref) = body.provider_ref.as_deref().map(str::trim).filter(|r| !r.is_empty()) else {
                return Err(Error::invalid("provider_ref", "Enter the payment's own number at the provider."));
            };
            pay_links::of_no_other(tx, id, provider.as_deref(), provider_ref).await?;
            let (true, Some(at), Some(_)) = (asked, at, payer) else {
                return Err(Error::conflict(
                    "The payer is not in this copy, so Harbor can't record the payment. Sort it out with them and choose that it was sorted out.",
                ));
            };
            let paid = Outcome::Paid { provider_ref: provider_ref.to_owned(), amount_minor, currency: currency.clone() };
            if !book(&app, tx, id, at, paid).await? {
                return Err(Error::conflict(
                    "Another payment of this payer is on its way, so this one can't be recorded yet. Try again when that one has ended.",
                ));
            }
            "booked"
        }
        "not_taken" if state == "paid" => return Err(Error::conflict("The provider says that this was paid.")),
        "not_taken" if look_up && !body.looked_up => {
            let name = provider::name(provider.as_deref().unwrap_or_default());
            return Err(Error::invalid(
                "looked_up",
                format!("Harbor can't ask {name} about this payment. Look it up there by its reference first, and say that you did."),
            ));
        }
        "not_taken" => "not_taken",
        "settled" => "settled",
        _ => return Err(Error::invalid("answer", "Choose paid, not_taken or settled.")),
    };
    let actor = caller.actor();
    sqlx::query("UPDATE billing.lost_payment SET state = $2, provider_ref = coalesce($3, provider_ref), answered_by = $4, answered_why = $5, answered_at = now() WHERE id = $1")
        .bind(id)
        .bind(now)
        .bind(&body.provider_ref)
        .bind(&actor)
        .bind(&reason)
        .execute(&mut **tx)
        .await?;
    let person: Option<Uuid> = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(payer).fetch_optional(&mut **tx).await?.flatten();
    let after = json!({ "answer": body.answer, "amount_minor": amount_minor, "currency": currency, "reason": reason, "club_id": club });
    audit(tx, &actor, "billing.lost_payment_answered", ("payment", id), person, None, Some(after)).await?;
    let clubs = caller.clubs("billing.write")?;
    let payments = page(tx, &clubs, None, None).await?;
    let next = payments.last().filter(|_| payments.len() as i64 == PAGE).map(|p| p.id);
    let answer = Answer::unversioned(StatusCode::OK, &LostPayments { payments, next })?;
    let answer = change.finish(&app, answer).await?;
    app.publish().await;
    Ok(answer)
}
