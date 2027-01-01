//! What was paid and given back between the backup and the restore. Harbor's own files name every payment and refund that was
//! asked for, and a provider that can list them says what became of each. What nobody can say waits for a person, and holds back only its payer.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::invoices;
use super::ledger::PAYER;
use super::on_record::{self, Asked};
use super::pay_links;
use super::payments::{self, Heard, Taken};
use super::provider::{self, Answer as Said, Found, FoundBack, Outcome, RefundOutcome, Since, What};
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
/// What a refund says for itself that had to be written down again. The reason somebody gave is not kept in any file.
const GIVEN_BACK: &str = "Given back before the database was restored";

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
         WHERE resumed_at IS NULL OR EXISTS (SELECT 1 FROM billing.lost_payment l WHERE l.put_back_id = b.id AND l.state IN ('not_known', 'paid'))
           OR EXISTS (SELECT 1 FROM billing.lost_refund l WHERE l.put_back_id = b.id AND l.state IN ('not_known', 'given_back')) ORDER BY found_at DESC LIMIT 1",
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
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club ORDER BY id").fetch_all(&app.pool).await?;
    let newest: Vec<Vec<(Uuid, Asked)>> = stream::iter(clubs)
        .map(|club| async move { Ok::<_, Error>(on_record::read_beside(app, club).await?.unwrap_or_default().into_iter().map(|a| (club, a)).collect()) })
        .buffer_unordered(8)
        .try_collect()
        .await?;
    note(app, open.id, newest.into_iter().flatten()).await?;
    // Back to the first day from which everything is here. Something can have been recorded between the restore and the moment
    // it was noticed, so the newest payment alone does not say which day that is.
    let enough = open.knows_until.map(|t| (t - EARLIER).date_naive());
    for day in today.date_naive().iter_days().rev().take_while(|day| *day >= oldest.date_naive()) {
        let asked = on_record::batches(app, day).await?;
        let some = !asked.is_empty();
        if !note(app, open.id, asked.into_iter()).await? && some && enough.is_some_and(|enough| day <= enough) {
            break;
        }
    }
    let gone = on_record::files_are_gone(app).await?;
    let mut tx = app.pool.begin().await?;
    before_the_first(&mut tx, open.id).await?;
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

/// Writes down those of them that the database does not know. Says whether there were any.
async fn note(app: &App, put_back: Uuid, asked: impl Iterator<Item = (Uuid, Asked)>) -> Result<bool> {
    let all: HashMap<Uuid, (Uuid, Asked)> = asked.map(|(club, a)| (a.id, (club, a))).collect();
    let (refunds, payments): (Vec<_>, Vec<_>) = all.into_values().partition(|(_, a)| a.back.payment_id.is_some());
    let written =
        |all: Vec<(Uuid, Asked)>| all.into_iter().map(|(club, a)| Ok(json!({ "club": club, "asked": serde_json::to_value(a)? }))).collect::<Result<Vec<_>>>();
    let rows = written(payments)?;
    let mut any = false;
    for some in rows.chunks(1000) {
        let missing: i64 = sqlx::query_scalar(
            "WITH lost AS (
               SELECT (r ->> 'club')::uuid AS club, r -> 'asked' AS a FROM jsonb_array_elements($2) r WHERE NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.id = (r #>> '{asked,id}')::uuid)
             ), noted AS (
               INSERT INTO billing.lost_payment (id, put_back_id, club_id, payer, account_id, provider_account_id, provider, amount_minor, currency, asked_at, cause, asked)
               SELECT (a ->> 'id')::uuid, $1, club, (a ->> 'account_id')::uuid, (SELECT id FROM billing.account WHERE id = (a ->> 'account_id')::uuid),
                 (SELECT id FROM billing.provider_account WHERE id = (a ->> 'provider_account_id')::uuid), a ->> 'provider', (a ->> 'amount_minor')::bigint, a ->> 'currency',
                 (a ->> 'created_at')::timestamptz, a ->> 'cause', a
               FROM lost ON CONFLICT (id) DO NOTHING
             ) SELECT count(*) FROM lost",
        )
        .bind(put_back)
        .bind(Value::from(some))
        .fetch_one(&app.pool)
        .await?;
        any |= missing > 0;
    }
    for some in written(refunds)?.chunks(1000) {
        let missing: i64 = sqlx::query_scalar(
            "WITH lost AS (
               SELECT (r ->> 'club')::uuid AS club, r -> 'asked' AS a FROM jsonb_array_elements($2) r WHERE NOT EXISTS (SELECT 1 FROM billing.refund b WHERE b.id = (r #>> '{asked,id}')::uuid)
             ), noted AS (
               INSERT INTO billing.lost_refund (id, put_back_id, club_id, account_id, payment_id, provider_account_id, provider, amount_minor, currency, asked_at, owes_less)
               SELECT (a ->> 'id')::uuid, $1, club, coalesce((SELECT account_id FROM billing.payment WHERE id = (a ->> 'payment_id')::uuid), (SELECT id FROM billing.account WHERE id = (a ->> 'account_id')::uuid)),
                 (a ->> 'payment_id')::uuid, (SELECT id FROM billing.provider_account WHERE id = (a ->> 'provider_account_id')::uuid), a ->> 'provider', (a ->> 'amount_minor')::bigint,
                 a ->> 'currency', (a ->> 'created_at')::timestamptz, (a ->> 'owes_less')::boolean
               FROM lost ON CONFLICT (id) DO NOTHING
             ) SELECT count(*) FROM lost",
        )
        .bind(put_back)
        .bind(Value::from(some))
        .fetch_one(&app.pool)
        .await?;
        any |= missing > 0;
    }
    Ok(any)
}

/// The newest payment from before the restore is older than the first one that is missing, and than the first refund.
async fn before_the_first(tx: &mut PgConnection, put_back: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE billing.put_back b SET knows_until = (SELECT max(created_at) FROM billing.payment WHERE created_at < l.first)
         FROM (SELECT least((SELECT min(asked_at) FROM billing.lost_payment WHERE put_back_id = $1), (SELECT min(asked_at) FROM billing.lost_refund WHERE put_back_id = $1)) AS first) l WHERE b.id = $1 AND l.first < b.knows_until",
    )
    .bind(put_back)
    .execute(tx)
    .await?;
    Ok(())
}

/// Asks each account whose provider can list what it took. Clubs that share a key are asked for once.
async fn ask_providers(app: &App, open: &Open) -> Result<()> {
    sqlx::query(
        "INSERT INTO billing.put_back_list (put_back_id, provider_account_id, since, sign, sign_seen)
         SELECT DISTINCT ON (a.provider, CASE WHEN a.provider = 'demo' THEN a.id::text ELSE a.key_name END) $1, a.id, least($3, coalesce(s.created_at, $3)) - CASE WHEN few THEN interval '7 days' ELSE interval '1 day' END, s.id, a.provider = 'demo'
         FROM billing.provider_account a LEFT JOIN LATERAL (
           SELECT p.id, p.created_at FROM billing.payment p JOIN billing.provider_account b ON b.id = p.provider_account_id
           WHERE b.provider = a.provider AND (b.id = a.id OR (a.provider <> 'demo' AND b.key_name = a.key_name)) AND p.state = 'paid' AND p.provider_ref IS NOT NULL
             AND p.found_ref IS NULL AND p.cause <> 'history' AND p.created_at > now() - interval '60 days' ORDER BY p.created_at DESC LIMIT 1) s ON true
         -- A long list takes its time, and a short one is read a little further back.
         CROSS JOIN (SELECT count(*) < 10000 AS few FROM (SELECT 1 FROM billing.payment WHERE created_at > now() - interval '7 days' LIMIT 10000) n) n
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
        "UPDATE billing.put_back_list l SET begun_at = now(), asked_at = NULL, after = NULL, refunds = false, sign_seen = a.provider = 'demo' FROM billing.provider_account a
         WHERE l.put_back_id = $1 AND a.id = l.provider_account_id AND l.read_at < now() - interval '1 hour' AND l.read_at >= l.begun_at AND EXISTS (
           SELECT 1 FROM (SELECT provider_account_id FROM billing.lost_payment WHERE state = 'not_known' OR (state = 'paid' AND said ? 'pending')
             UNION ALL SELECT provider_account_id FROM billing.lost_refund WHERE state = 'not_known') p JOIN billing.provider_account b ON b.id = p.provider_account_id
           WHERE b.provider = a.provider AND (b.id = a.id OR (a.provider <> 'demo' AND b.key_name = a.key_name)))",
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
    let (since, after, refunds): (DateTime<Utc>, Option<String>, bool) = sqlx::query_as(
        "UPDATE billing.put_back_list SET asked_at = now(), failure = NULL WHERE put_back_id = $1 AND provider_account_id = $2 RETURNING since, after, refunds",
    )
    .bind(put_back)
    .bind(account)
    .fetch_one(&mut *tx)
    .await?;
    let asks = payments::provider_account(&mut tx, account).await?;
    let ask = payments::question(&mut tx, &asks, "since", put_back, What::Since(Since { since, after, refunds })).await?;
    tx.commit().await?;
    Box::pin(payments::send(app, ask)).await
}

/// Takes one piece of a provider's list, and asks for the next. Only what was read to its end counts as read.
pub(super) async fn heard(app: &App, h: &Heard, asked: &Since) -> Result<Taken> {
    let account = h.ask.provider_account;
    let (found, refunds, next, failure) = match &h.said {
        Said::Since { found, refunds, next } => (found.as_slice(), refunds.as_slice(), next.clone(), None),
        Said::Refused { why, .. } | Said::Unknown { why } => (&[][..], &[][..], None, Some(why.clone())),
        _ => (&[][..], &[][..], None, Some("The provider's answer did not match the request.".into())),
    };
    let mut tx = app.pool.begin().await?;
    let put_back: Option<Uuid> = sqlx::query_scalar(
        "SELECT l.put_back_id FROM billing.provider_ask q JOIN billing.put_back_list l ON l.put_back_id = q.subject_id AND l.provider_account_id = q.provider_account_id
         WHERE q.id = $1 AND q.answered_at IS NULL AND l.after IS NOT DISTINCT FROM $2 AND l.refunds = $3 FOR UPDATE OF l",
    )
    .bind(h.ask.id)
    .bind(&asked.after)
    .bind(asked.refunds)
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
    take_down_refunds(&mut tx, put_back, &same, refunds).await?;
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
    // The refunds come after the payments, so each finds the payment it gives back.
    let then = failure.is_none() && next.is_none() && !asked.refunds;
    if then {
        sqlx::query("UPDATE billing.put_back_list SET refunds = true WHERE put_back_id = $1 AND provider_account_id = $2")
            .bind(put_back)
            .bind(account)
            .execute(&mut *tx)
            .await?;
    }
    let ended = failure.is_none() && next.is_none() && asked.refunds;
    // One that is missing from close to where the list began says that the copy is older than it looked.
    let further = if ended {
        before_the_first(&mut tx, put_back).await?;
        sqlx::query(
            "UPDATE billing.put_back_list l SET since = least(b.knows_until - interval '1 day', l.since - (b.found_at - l.since)), after = NULL, refunds = false, asked_at = NULL FROM billing.put_back b
             WHERE b.id = l.put_back_id AND l.put_back_id = $1 AND l.provider_account_id = $2 AND b.knows_until - interval '1 day' < l.since AND l.since > b.found_at - make_interval(days => $3)",
        )
        .bind(put_back)
        .bind(account)
        .bind(on_record::DAYS as i32)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0
    } else {
        false
    };
    if ended && !further {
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
            sqlx::query(
                "UPDATE billing.lost_refund SET state = 'not_given', answered_at = now() WHERE state = 'not_known' AND provider_ref IS NULL AND provider_account_id = ANY($1) AND asked_at < $2
                   AND asked_at >= (SELECT since FROM billing.put_back_list WHERE put_back_id = $3 AND provider_account_id = $4 AND sign_seen)",
            )
            .bind(&same)
            .bind(begun - ARRIVES)
            .bind(put_back)
            .bind(account)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    write_down(app).await?;
    if further || then || (failure.is_none() && next.is_some()) {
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
                    back: on_record::Back::default(),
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

/// Puts the refunds a provider lists beside what the files say. One that somebody made at the provider itself waits for a person, who
/// says whether it also comes off the bill, unless Harbor heard of it before.
async fn take_down_refunds(tx: &mut PgConnection, put_back: Uuid, same: &[Uuid], refunds: &[FoundBack]) -> Result<()> {
    if refunds.is_empty() {
        return Ok(());
    }
    let (ids, refs): (Vec<Uuid>, Vec<&str>) = (refunds.iter().filter_map(|r| r.reference).collect(), refunds.iter().map(|r| r.provider_ref.as_str()).collect());
    let known: Vec<(Uuid, Option<String>)> = sqlx::query_as("SELECT id, provider_ref FROM billing.refund WHERE id = ANY($1) OR provider_ref = ANY($2)")
        .bind(ids)
        .bind(&refs)
        .fetch_all(&mut *tx)
        .await?;
    let heard: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT about #>> '{refund,provider_ref}' FROM billing.provider_notice
         WHERE provider_account_id = ANY($1) AND about #>> '{refund,provider_ref}' = ANY($2) AND received_at < (SELECT found_at FROM billing.put_back WHERE id = $3)",
    )
    .bind(same)
    .bind(&refs)
    .bind(put_back)
    .fetch_all(&mut *tx)
    .await?;
    for r in refunds {
        if known.iter().any(|(id, its)| r.reference == Some(*id) || its.as_deref() == Some(r.provider_ref.as_str()))
            || (r.reference.is_none() && heard.contains(&r.provider_ref))
        {
            continue;
        }
        if !matches!(r.outcome, RefundOutcome::Done { .. } | RefundOutcome::Accepted { .. }) {
            sqlx::query("UPDATE billing.lost_refund SET state = 'not_given', answered_at = now() WHERE id = $1 AND state = 'not_known'")
                .bind(r.reference)
                .execute(&mut *tx)
                .await?;
            continue;
        }
        sqlx::query(
            "INSERT INTO billing.lost_refund (id, put_back_id, club_id, account_id, payment_id, provider_account_id, provider, provider_ref, amount_minor, currency, asked_at, said, state)
             SELECT $1, $2, p.club_id, p.account_id, p.id, p.provider_account_id, p.provider, $5, $6, $7, $8, $9, 'given_back' FROM (
               SELECT id, club_id, account_id, provider_account_id, provider FROM billing.payment WHERE provider_account_id = ANY($10) AND (id = $3 OR provider_ref = $4)
               UNION ALL SELECT id, club_id, account_id, provider_account_id, provider FROM billing.lost_payment WHERE provider_account_id = ANY($10) AND (id = $3 OR provider_ref = $4) LIMIT 1) p
             ON CONFLICT (id) DO UPDATE SET state = 'given_back', provider_ref = $5, said = $9, answered_at = NULL WHERE lost_refund.state IN ('not_known', 'not_given', 'given_back')",
        )
        .bind(r.reference.unwrap_or_else(|| number_of(&r.provider_ref)))
        .bind(put_back)
        .bind(r.payment)
        .bind(&r.payment_ref)
        .bind(&r.provider_ref)
        .bind(r.amount_minor)
        .bind(&r.currency)
        .bind(r.created_at)
        .bind(serde_json::to_value(&r.outcome)?)
        .bind(same)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Harbor's number for a refund it never asked for, the same however often it is read.
fn number_of(provider_ref: &str) -> Uuid {
    let mut first = [0; 16];
    first.copy_from_slice(&Sha256::digest(format!("refund {provider_ref}"))[..16]);
    Uuid::new_v8(first)
}

/// Writes every lost payment down again that is known to be paid, one after the other, with what was given back of it. One that
/// cannot be written waits for a person.
async fn write_down(app: &App) -> Result<()> {
    let paid: Vec<(Uuid, Uuid, Value)> = sqlx::query_as(
        // Not before the refunds were read as well, so none stands there as paid in full that was given back.
        "SELECT p.id, p.provider_account_id, p.said FROM billing.lost_payment p JOIN billing.provider_account b ON b.id = p.provider_account_id
         WHERE p.state = 'paid' AND p.asked IS NOT NULL AND p.said IS NOT NULL AND p.account_id IS NOT NULL AND NOT EXISTS (
           SELECT 1 FROM billing.put_back_list l JOIN billing.provider_account a ON a.id = l.provider_account_id
           WHERE l.put_back_id = p.put_back_id AND a.state = 'on' AND a.provider = b.provider AND (a.id = b.id OR (a.provider <> 'demo' AND a.key_name = b.key_name)) AND coalesce(l.read_at, '-infinity') < l.begun_at)
         ORDER BY p.asked_at, p.id",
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
    let told: Vec<(Uuid, Value)> = sqlx::query_as(
        "SELECT DISTINCT ON (l.id) l.id, n.about -> 'refund' -> 'outcome' FROM billing.lost_refund l JOIN billing.provider_notice n ON (n.about #>> '{refund,reference}') = l.id::text
         WHERE l.state = 'not_known' AND (n.about #> '{refund,outcome}') ?| ARRAY['done', 'failed'] ORDER BY l.id, n.received_at DESC",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, said) in told {
        refund_is(&mut *app.pool.acquire().await?, id, &serde_json::from_value(said)?).await?;
    }
    // Those of payments the database has already.
    let back: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.id FROM billing.lost_refund r JOIN billing.payment p ON p.id = r.payment_id WHERE r.state = 'given_back' AND r.owes_less IS NOT NULL AND p.state = 'paid' ORDER BY r.asked_at, r.id",
    )
    .fetch_all(&app.pool)
    .await?;
    for id in back {
        let mut tx = app.pool.begin().await?;
        match book_refund(&mut tx, id).await {
            Ok(true) => tx.commit().await?,
            Ok(false) => {}
            Err(e) => tracing::error!(refund = %id, error = %e, "a refund from before the restore could not be written down yet"),
        }
    }
    Ok(())
}

/// Keeps what the provider says became of a refund that the database does not know.
async fn refund_is(db: &mut PgConnection, id: Uuid, outcome: &RefundOutcome) -> Result<()> {
    let provider_ref = match outcome {
        RefundOutcome::Done { provider_ref } => Some(provider_ref.clone()),
        RefundOutcome::Failed { provider_ref, .. } => provider_ref.clone(),
        _ => return Ok(()),
    };
    sqlx::query(
        "UPDATE billing.lost_refund SET state = CASE WHEN $3 ? 'done' THEN 'given_back' ELSE 'not_given' END, provider_ref = coalesce($2, provider_ref), said = $3, answered_at = CASE WHEN $3 ? 'done' THEN NULL ELSE now() END
         WHERE id = $1 AND state IN ('not_known', 'given_back', 'not_given')",
    )
    .bind(id)
    .bind(provider_ref)
    .bind(serde_json::to_value(outcome)?)
    .execute(db)
    .await?;
    Ok(())
}

/// Takes down a notice about a refund that the database does not know.
pub(super) async fn told_refund(tx: &mut PgConnection, accounts: &[Uuid], id: Uuid, outcome: &RefundOutcome) -> Result<()> {
    let payment: Option<Uuid> = sqlx::query_scalar(
        "SELECT payment_id FROM billing.lost_refund l WHERE id = $1 AND provider_account_id = ANY($2) AND NOT EXISTS (SELECT 1 FROM billing.refund r WHERE r.id = l.id)",
    )
    .bind(id)
    .bind(accounts)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(payment) = payment else { return Ok(()) };
    let here: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.payment WHERE id = $1)").bind(payment).fetch_one(&mut *tx).await?;
    if here {
        payments::held(tx, payment).await?;
    }
    refund_is(tx, id, outcome).await?;
    book_refund(tx, id).await?;
    Ok(())
}

/// Writes down what was given back of a payment that stands in the database again.
pub(super) async fn book_refunds_of(tx: &mut PgConnection, payment: Uuid) -> Result<()> {
    let back: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.lost_refund WHERE payment_id = $1 AND state = 'given_back' AND owes_less IS NOT NULL ORDER BY asked_at, id")
            .bind(payment)
            .fetch_all(&mut *tx)
            .await?;
    for id in back {
        book_refund(tx, id).await?;
    }
    Ok(())
}

/// Writes a refund down again with what the provider said about it, both or nothing. False when that cannot be done: the payment is not
/// there or not paid, nobody said whether it comes off the bill, or less is left of the payment.
async fn book_refund(tx: &mut PgConnection, id: Uuid) -> Result<bool> {
    let of: Option<Uuid> = sqlx::query_scalar("SELECT p.id FROM billing.lost_refund r JOIN billing.payment p ON p.id = r.payment_id WHERE r.id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(payment) = of else { return Ok(false) };
    payments::held(tx, payment).await?;
    let mut saving = Connection::begin(&mut *tx).await?;
    let said: Option<Value> = sqlx::query_scalar(
        "WITH new AS (
           INSERT INTO billing.refund (id, payment_id, account_id, amount_minor, currency, reason, owes_less, state, actor, created_at)
           SELECT r.id, p.id, p.account_id, r.amount_minor, r.currency, $2, r.owes_less, 'sent', $3, r.asked_at FROM billing.lost_refund r JOIN billing.payment p ON p.id = r.payment_id
           WHERE r.id = $1 AND r.state IN ('given_back', 'not_given') AND r.said IS NOT NULL AND r.owes_less IS NOT NULL AND p.state = 'paid' AND p.currency = r.currency
             AND r.amount_minor <= p.taken_minor - (SELECT coalesce(sum(b.amount_minor), 0) FROM billing.refund b WHERE b.payment_id = p.id AND b.state <> 'failed')
           ON CONFLICT DO NOTHING RETURNING id
         ) SELECT r.said FROM billing.lost_refund r JOIN new ON new.id = r.id",
    )
    .bind(id)
    .bind(GIVEN_BACK)
    .bind(super::harbor())
    .fetch_optional(&mut *saving)
    .await?;
    let Some(said) = said else { return Ok(false) };
    Box::pin(payments::refund_said(&mut saving, id, &Said::Refund(serde_json::from_value(said)?))).await?;
    sqlx::query("UPDATE billing.lost_refund SET state = 'booked', answered_at = now() WHERE id = $1 AND state = 'given_back'")
        .bind(id)
        .execute(&mut *saving)
        .await?;
    saving.commit().await?;
    Ok(true)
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
        book_refunds_of(tx, id).await?;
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
            (_, Some(why)) => {
                Some(format!("Harbor could not read the payments and refunds at {}: {why}", provider::name(self.at.as_deref().unwrap_or_default())))
            }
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
    /// Harbor's own number for the payment or refund, which the provider was given as its reference.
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
    /// `not_known` until somebody says what became of it. `paid`, or `given_back` for a refund, when the provider says so and Harbor could not write it down.
    pub state: String,
    /// Harbor can't ask this provider, so a person has to look it up by its reference.
    pub look_up: bool,
    /// The payment that this is a refund of. Empty for a payment.
    pub refund_of: Option<Uuid>,
    /// Nobody wrote down whether this refund also comes off the bill, so whoever answers has to say it.
    pub ask_bill: bool,
}

/// The first of them, and how many there are, at the clubs the caller may see.
pub(super) async fn first(db: &mut PgConnection, clubs: &Option<Vec<Uuid>>) -> Result<(Vec<LostPayment>, i64)> {
    let total: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM billing.lost_payment l WHERE l.state IN ('not_known', 'paid') AND ($1::uuid[] IS NULL OR l.club_id = ANY($1)))
           + (SELECT count(*) FROM billing.lost_refund l WHERE l.state IN ('not_known', 'given_back') AND ($1::uuid[] IS NULL OR l.club_id = ANY($1)))",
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
           l.provider IS NOT NULL AND l.provider <> ALL($1) AS look_up, l.refund_of, l.ask_bill
         FROM (
           SELECT id, club_id, account_id, amount_minor, currency, asked_at, provider, provider_ref, state, NULL::uuid AS refund_of, false AS ask_bill FROM billing.lost_payment WHERE state IN ('not_known', 'paid')
           UNION ALL SELECT id, club_id, account_id, amount_minor, currency, asked_at, provider, provider_ref, state, payment_id, owes_less IS NULL FROM billing.lost_refund WHERE state IN ('not_known', 'given_back')
         ) l LEFT JOIN billing.account a ON a.id = l.account_id
         WHERE ($2::uuid[] IS NULL OR l.club_id = ANY($2)) AND ($3::uuid IS NULL OR l.club_id = $3) AND ($4::uuid IS NULL OR (l.asked_at, l.id) > (SELECT asked_at, id FROM billing.lost_payment WHERE id = $4 UNION ALL SELECT asked_at, id FROM billing.lost_refund WHERE id = $4)) ORDER BY l.asked_at, l.id LIMIT {PAGE}"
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

/// Payments and refunds from before a restore that nobody can say anything about yet. Harbor charges their payers nothing by itself until somebody answers.
#[utoipa::path(get, path = "/v1/billing/put-back/payments", operation_id = "listLostPayments", tag = "Billing", params(LostFind), responses((status = 200, body = LostPayments)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<LostFind>) -> Result<Json<LostPayments>> {
    let clubs = caller.clubs("billing.read")?;
    let payments = page(&mut *app.pool.acquire().await?, &clubs, q.club_id, q.after).await?;
    let next = payments.last().filter(|_| payments.len() as i64 == PAGE).map(|p| p.id);
    Ok(Json(LostPayments { payments, next }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LostAnswer {
    /// `paid` or `not_taken` for a payment, `given_back` or `not_given` for a refund, or `settled` when it was sorted out another way.
    pub answer: String,
    /// How the provider calls it. Needed for `paid`, and for `given_back` when the provider did not say it itself.
    pub provider_ref: Option<String>,
    /// That somebody looked it up at the provider by its reference. Needed for `not_taken` and `not_given` when `look_up` is true.
    #[serde(default)]
    pub looked_up: bool,
    /// Whether the refund also comes off the bill. When false they owe it again. Needed for `given_back` when `ask_bill` is true.
    pub owes_less: Option<bool>,
    pub reason: String,
}

/// Say what became of a payment or refund from before a restore. Only a person who just signed in can.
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
    let clubs = caller.clubs("billing.write")?;
    if sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM billing.lost_refund WHERE id = $1)").bind(id).fetch_one(&mut **tx).await? {
        answer_refund(tx, &caller, id, &body, &reason).await?;
        let answer = Answer::unversioned(StatusCode::OK, &still(tx, &clubs).await?)?;
        let answer = change.finish(&app, answer).await?;
        app.publish().await;
        return Ok(answer);
    }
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
    let answer = Answer::unversioned(StatusCode::OK, &still(tx, &clubs).await?)?;
    let answer = change.finish(&app, answer).await?;
    app.publish().await;
    Ok(answer)
}

/// What is left to answer.
async fn still(tx: &mut PgConnection, clubs: &Option<Vec<Uuid>>) -> Result<LostPayments> {
    let payments = page(tx, clubs, None, None).await?;
    let next = payments.last().filter(|_| payments.len() as i64 == PAGE).map(|p| p.id);
    Ok(LostPayments { payments, next })
}

#[derive(FromRow)]
struct LostRefund {
    club_id: Uuid,
    account_id: Option<Uuid>,
    payment_id: Uuid,
    state: String,
    provider: Option<String>,
    provider_ref: Option<String>,
    amount_minor: i64,
    currency: String,
    owes_less: Option<bool>,
}

async fn answer_refund(tx: &mut PgConnection, caller: &Caller, id: Uuid, body: &LostAnswer, reason: &str) -> Result<()> {
    let payment: Option<Uuid> = sqlx::query_scalar("SELECT p.id FROM billing.lost_refund r JOIN billing.payment p ON p.id = r.payment_id WHERE r.id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(payment) = payment {
        payments::held(tx, payment).await?;
    }
    let r: LostRefund = sqlx::query_as(
        "SELECT club_id, account_id, payment_id, state, provider, provider_ref, amount_minor, currency::text AS currency, owes_less FROM billing.lost_refund WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    caller.need_of("billing.write", r.club_id, "payment")?;
    let (actor, known) = (caller.actor(), r.state == "given_back");
    if !known && r.state != "not_known" {
        return Err(Error::conflict("This refund was answered already."));
    }
    let now = match body.answer.as_str() {
        "given_back" => {
            let typed = body.provider_ref.as_deref().map(str::trim).filter(|n| !n.is_empty());
            let Some(provider_ref) = r.provider_ref.as_deref().filter(|_| known).or(typed) else {
                return Err(Error::invalid("provider_ref", "Enter the refund's own number at the provider."));
            };
            let Some(owes_less) = r.owes_less.or(body.owes_less) else {
                return Err(Error::invalid("owes_less", "Say whether the refund also comes off the bill."));
            };
            if payment.is_none() {
                return Err(Error::conflict("The payment this gives back is not recorded here yet. Answer that one first."));
            }
            let other: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE r.provider_ref = $1 AND p.provider IS NOT DISTINCT FROM $2)
                   OR EXISTS (SELECT 1 FROM billing.lost_refund WHERE provider_ref = $1 AND provider IS NOT DISTINCT FROM $2 AND id <> $3)",
            )
            .bind(provider_ref)
            .bind(&r.provider)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            if other {
                return Err(Error::invalid("provider_ref", "Another refund has this number already."));
            }
            let said = serde_json::to_value(RefundOutcome::Done { provider_ref: provider_ref.to_owned() })?;
            sqlx::query("UPDATE billing.lost_refund SET state = 'given_back', provider_ref = $2, owes_less = $3, said = $4 WHERE id = $1")
                .bind(id)
                .bind(provider_ref)
                .bind(owes_less)
                .bind(said)
                .execute(&mut *tx)
                .await?;
            if !book_refund(tx, id).await? {
                return Err(Error::conflict(
                    "The payment is not paid here, or less than this is left of it, so the refund can't be recorded. Look at the payment first.",
                ));
            }
            "booked"
        }
        "not_given" if known => return Err(Error::conflict("The provider says that this was given back.")),
        "not_given" if r.provider.as_deref().is_some_and(|p| !provider::LISTS.contains(&p)) && !body.looked_up => {
            let name = provider::name(r.provider.as_deref().unwrap_or_default());
            return Err(Error::invalid(
                "looked_up",
                format!("Harbor can't ask {name} about this refund. Look it up there by its reference first, and say that you did."),
            ));
        }
        "not_given" => "not_given",
        "settled" => "settled",
        _ => return Err(Error::invalid("answer", "Choose given_back, not_given or settled.")),
    };
    sqlx::query("UPDATE billing.lost_refund SET state = $2, answered_by = $3, answered_why = $4, answered_at = now() WHERE id = $1")
        .bind(id)
        .bind(now)
        .bind(&actor)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
    let person: Option<Uuid> =
        sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(r.account_id).fetch_optional(&mut *tx).await?.flatten();
    let after =
        json!({ "answer": body.answer, "amount_minor": r.amount_minor, "currency": r.currency, "reason": reason, "club_id": r.club_id, "refund_id": id });
    audit(tx, &actor, "billing.lost_refund_answered", ("payment", r.payment_id), person, None, Some(after)).await?;
    Ok(())
}
