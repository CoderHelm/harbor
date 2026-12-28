//! Reading the payouts of a provider that gives them page by page. First the list of payouts, then the lines of one payout after
//! the other, in parts that are kept until the last one is here. Only then does the payout go into the books, and whole.
//!
//! Accounts that are one place at the provider are read once for all of them, and one question at a time.

use std::collections::HashMap;
use std::time::Instant;

use chrono::{DateTime, Days, NaiveDate, Utc};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::matching;
use super::payments::{Heard, ProviderAccount, Until, provider_account, question, send};
use super::provider::{Answer as Said, LinesOf, Paid, Payout, PayoutLine, What, Whom};
use super::settings::Club;
use super::stops;
use crate::app::App;
use crate::db::fixed;
use crate::error::{Error, Result};

/// A report `r` of the place the account `v` is at.
const HERE: &str = "r.provider = v.provider AND r.key_name = v.key_name AND r.merchant_account IS NOT DISTINCT FROM v.settings ->> 'merchant_account'";

/// A payout of the report `r` that has not all of its lines yet.
const OPEN: &str = "r.read_at IS NULL AND r.provider_ref IS NOT NULL";

/// Whether the report `r` should have been in the books long ago. A payout that is asked for may wait for the provider for a while.
pub(crate) const LATE: &str = "r.read_at IS NULL AND coalesce(r.whole_at, r.arrived_at) < now() - CASE WHEN r.provider_ref IS NULL OR r.whole_at IS NOT NULL THEN interval '2 hours' ELSE interval '2 days' END";

/// Whether nobody could read the payouts of the account `v` to their end for two days. How far they were read is known by the day.
pub(crate) const NOT_READ: &str = "v.state = 'on' AND v.provider NOT IN ('demo', 'adyen') AND coalesce(v.payouts_to, v.updated_at) < now() - interval '3 days'";

/// Asks for the payouts since the last time. Of several accounts at one place the first asks for all of them, or the one whose
/// address was `told` that there is a payout.
pub(super) async fn ask(app: &App, club: &Club, told: Option<Uuid>) -> Result<()> {
    let mut asks = Vec::new();
    let mut tx = app.pool.begin().await?;
    // Adyen sends its report by itself. An account that was switched off still pays out what it took before.
    let asked = |a: &str| format!("{a}.provider <> 'adyen' AND ({a}.state = 'on' OR {a}.updated_at > now() - interval '90 days')");
    let accounts: Vec<(Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(fixed(format!(
        "SELECT a.id, w.read_to FROM billing.provider_account a CROSS JOIN LATERAL
           (SELECT (array_agg(b.id ORDER BY b.id))[1] AS first, CASE WHEN count(*) = count(b.payouts_to) THEN min(b.payouts_to) END AS read_to
            FROM billing.provider_account b JOIN platform.club c ON c.id = b.club_id WHERE {} AND (b.id = a.id OR (c.state <> 'closed' AND b.provider = a.provider AND a.provider <> 'demo'
              AND b.key_name = a.key_name AND b.settings ->> 'merchant_account' IS NOT DISTINCT FROM a.settings ->> 'merchant_account'))) w
         WHERE a.club_id = $1 AND {} AND (a.id = w.first OR a.id = $2) ORDER BY a.id",
        asked("b"),
        asked("a")
    )))
    .bind(club.id)
    .bind(told)
    .fetch_all(&mut *tx)
    .await?;
    for (id, read_to) in accounts {
        // A few days again each time, since a payout can be reported late.
        let since = read_to.map_or(club.today - Days::new(30), |t| t.date_naive() - Days::new(5));
        let account: ProviderAccount = provider_account(&mut tx, id).await?;
        asks.push(question(&mut tx, &account, "payouts", id, What::Payouts { since, until: club.today, after: None }).await?);
    }
    tx.commit().await?;
    for ask in asks {
        send(app, ask).await?;
    }
    Ok(())
}

/// Writes down which payouts have to be read. One that is in the books, or being read, is left as it is.
pub(super) async fn listed(tx: &mut PgConnection, account: Uuid, payouts: &[Paid], until: Option<NaiveDate>) -> Result<()> {
    let same = matching::hold_place(tx, account).await?;
    let read = matching::in_the_books(tx, account, &same, payouts.iter().map(|p| &p.provider_ref).collect()).await?;
    let new: Vec<&Paid> = payouts.iter().filter(|p| !read.contains(&p.provider_ref)).collect();
    sqlx::query(
        "INSERT INTO billing.payout_report (id, provider_account_id, payouts, provider, key_name, merchant_account, provider_ref, arrived_on, net_minor, currency, reading, read_until)
         SELECT x.id, v.id, 1, v.provider, v.key_name, v.settings ->> 'merchant_account', x.ref, x.arrived_on, x.net, x.currency, x.id, ''
         FROM billing.provider_account v, UNNEST($2::uuid[], $3::text[], $4::date[], $5::bigint[], $6::text[]) x (id, ref, arrived_on, net, currency) WHERE v.id = $1 ON CONFLICT DO NOTHING",
    )
    .bind(account)
    .bind(new.iter().map(|_| Uuid::now_v7()).collect::<Vec<_>>())
    .bind(new.iter().map(|p| &p.provider_ref).collect::<Vec<_>>())
    .bind(new.iter().map(|p| p.arrived_on).collect::<Vec<_>>())
    .bind(new.iter().map(|p| p.net_minor).collect::<Vec<_>>())
    .bind(new.iter().map(|p| &p.currency).collect::<Vec<_>>())
    .execute(&mut *tx)
    .await?;
    if let Some(until) = until {
        sqlx::query("UPDATE billing.provider_account SET payouts_listed_to = greatest(payouts_listed_to, $2::date::timestamptz), payouts_trouble = NULL WHERE id = ANY($1)")
            .bind(&same)
            .bind(until)
            .execute(tx)
            .await?;
    }
    Ok(())
}

/// Keeps some lines of a payout. Lines that are here already, or were asked for by an earlier reading, change nothing.
pub(super) async fn part(tx: &mut PgConnection, of: &LinesOf, lines: &[PayoutLine], next: Option<&str>) -> Result<()> {
    if !waits_for(tx, of).await? {
        return Ok(());
    }
    if next == Some(of.after.as_str()) {
        return Err(Error::Broken(anyhow::anyhow!("the provider named the same line twice as the last one")));
    }
    sqlx::query("INSERT INTO billing.payout_part (report_id, after, until, lines) VALUES ($1, $2, $3, $4)")
        .bind(of.report)
        .bind(&of.after)
        .bind(next)
        .bind(serde_json::to_value(lines)?)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE billing.payout_report SET read_until = coalesce($2, read_until), whole_at = CASE WHEN $2 IS NULL THEN now() END, asked_at = NULL, trouble = NULL WHERE id = $1",
    )
    .bind(of.report)
    .bind(next)
    .execute(tx)
    .await?;
    Ok(())
}

/// Whether a payout still waits for just these lines. It is held from here on.
async fn waits_for(tx: &mut PgConnection, of: &LinesOf) -> Result<bool> {
    let row: Option<bool> = sqlx::query_scalar(
        "SELECT read_at IS NULL AND whole_at IS NULL AND reading = $2 AND read_until = $3 FROM billing.payout_report WHERE id = $1 FOR UPDATE",
    )
    .bind(of.report)
    .bind(of.reading)
    .bind(&of.after)
    .fetch_optional(tx)
    .await?
    .flatten();
    Ok(row == Some(true))
}

/// Notes why the provider gave no answer. The regular work asks again, and reads first what has no trouble.
pub(super) async fn not_given(tx: &mut PgConnection, account: Uuid, what: &What, said: &Said) -> Result<()> {
    let (Said::Refused { why, .. } | Said::Unknown { why }) = said else { return Ok(()) };
    let What::PayoutLines(of) = what else {
        let same = matching::hold_place(tx, account).await?;
        sqlx::query("UPDATE billing.provider_account SET payouts_trouble = $2 WHERE id = ANY($1)").bind(same).bind(why).execute(tx).await?;
        return Ok(());
    };
    if !waits_for(tx, of).await? {
        return Ok(());
    }
    // It may not know the line any more behind which it was asked to go on.
    let anew = !of.after.is_empty() && matches!(said, Said::Refused { about, .. } if *about != Whom::Club);
    if anew {
        sqlx::query("DELETE FROM billing.payout_part WHERE report_id = $1").bind(of.report).execute(&mut *tx).await?;
    }
    sqlx::query(
        "UPDATE billing.payout_report SET asked_at = NULL, tries = tries + 1, trouble = $2, reading = CASE WHEN $3 THEN $4 ELSE reading END, read_until = CASE WHEN $3 THEN '' ELSE read_until END WHERE id = $1",
    )
    .bind(of.report)
    .bind(why)
    .bind(anew)
    .bind(Uuid::now_v7())
    .execute(tx)
    .await?;
    Ok(())
}

/// What follows once an answer about payouts is written down: the next question, or a payout that goes into the books. False when
/// time ran out before that was done.
pub(super) async fn after(app: &App, h: &Heard, until: Until, deadline: Option<Instant>) -> Result<bool> {
    match (&h.ask.what, &h.said) {
        (What::Payouts { since, until, .. }, Said::PayoutList { next: Some(next), .. }) => {
            let mut tx = app.pool.begin().await?;
            let account = provider_account(&mut tx, h.ask.provider_account).await?;
            let what = What::Payouts { since: *since, until: *until, after: Some(next.clone()) };
            let ask = question(&mut tx, &account, "payouts", account.id, what).await?;
            tx.commit().await?;
            send(app, ask).await?;
            Ok(true)
        }
        (What::Payouts { .. }, Said::PayoutList { .. }) | (What::PayoutLines(_), Said::PayoutLines { .. }) => {
            go_on(app, h.ask.provider_account, until, deadline).await
        }
        _ => Ok(true),
    }
}

/// A payout that is being read.
#[derive(FromRow)]
struct Open {
    id: Uuid,
    provider_account_id: Uuid,
    provider_ref: String,
    arrived_on: NaiveDate,
    net_minor: i64,
    currency: String,
    reading: Uuid,
    read_until: String,
    whole: bool,
}

/// Books what is here whole, and asks for the next part of what is not.
async fn go_on(app: &App, account: Uuid, until: Until, deadline: Option<Instant>) -> Result<bool> {
    loop {
        let mut tx = app.pool.begin().await?;
        let same = matching::hold_place(&mut tx, account).await?;
        sqlx::query("DELETE FROM billing.payout_part p USING billing.payout_report r WHERE r.id = p.report_id AND r.read_at IS NOT NULL AND r.provider_account_id = ANY($1)")
            .bind(&same)
            .execute(&mut *tx)
            .await?;
        let next: Option<Open> = sqlx::query_as(fixed(format!(
            "SELECT r.id, r.provider_account_id, r.provider_ref, r.arrived_on, r.net_minor, r.currency::text AS currency, r.reading, r.read_until, r.whole_at IS NOT NULL AS whole
             FROM billing.payout_report r JOIN billing.provider_account v ON v.id = $1 AND {HERE} WHERE {OPEN} ORDER BY r.whole_at IS NULL, r.tries, r.arrived_on, r.id LIMIT 1"
        )))
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(next) = next else {
            // Everything up to the end of the list is in the books.
            sqlx::query(
                "UPDATE billing.provider_account SET payouts_to = greatest(payouts_to, payouts_listed_to) WHERE id = ANY($1) AND payouts_listed_to IS NOT NULL",
            )
            .bind(&same)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(true);
        };
        if next.whole {
            tx.commit().await?;
            if !book(app, next, until, deadline).await? {
                return Ok(false);
            }
            stops::here().await;
            continue;
        }
        // A question whose answer has not come for this long was given up by the queue.
        let asked: bool = sqlx::query_scalar(fixed(format!(
            "SELECT EXISTS (SELECT 1 FROM billing.payout_report r JOIN billing.provider_account v ON v.id = $1 AND {HERE} WHERE {OPEN} AND r.whole_at IS NULL AND r.asked_at > now() - interval '45 minutes')"
        )))
        .bind(account)
        .fetch_one(&mut *tx)
        .await?;
        if asked {
            tx.commit().await?;
            return Ok(true);
        }
        sqlx::query("UPDATE billing.payout_report SET asked_at = now() WHERE id = $1").bind(next.id).execute(&mut *tx).await?;
        let from = provider_account(&mut tx, account).await?;
        let of = LinesOf { report: next.id, reading: next.reading, payout: next.provider_ref, after: next.read_until };
        let ask = question(&mut tx, &from, "payout_lines", next.id, What::PayoutLines(of)).await?;
        stops::here().await;
        tx.commit().await?;
        stops::here().await;
        send(app, ask).await?;
        return Ok(true);
    }
}

/// Puts a payout together and books it like one that came whole.
async fn book(app: &App, r: Open, until: Until, deadline: Option<Instant>) -> Result<bool> {
    let parts: Vec<(String, Option<String>, serde_json::Value)> =
        sqlx::query_as("SELECT after, until, lines FROM billing.payout_part WHERE report_id = $1").bind(r.id).fetch_all(&app.pool).await?;
    let mut parts: HashMap<String, (Option<String>, serde_json::Value)> = parts.into_iter().map(|(after, until, lines)| (after, (until, lines))).collect();
    let (mut lines, mut at) = (Vec::new(), Some(String::new()));
    while let Some(after) = at {
        let Some((next, some)) = parts.remove(&after) else {
            // Somebody else has booked it since.
            let read: bool = sqlx::query_scalar("SELECT read_at IS NOT NULL FROM billing.payout_report WHERE id = $1").bind(r.id).fetch_one(&app.pool).await?;
            return if read { Ok(true) } else { Err(Error::Broken(anyhow::anyhow!("a part of the payout {} is missing", r.id))) };
        };
        lines.extend(serde_json::from_value::<Vec<PayoutLine>>(some)?);
        at = next;
    }
    let sent = Payout { provider_ref: r.provider_ref, arrived_on: r.arrived_on, net_minor: r.net_minor, currency: r.currency, lines };
    matching::book(app, r.id, r.provider_account_id, &[&sent], until, deadline).await
}

/// Keeps in mind that a report could not be read, until the provider sends the same notice again and it can.
pub(super) async fn no_report(app: &App, account: Uuid, notice: &str, why: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO billing.payout_report (id, provider_account_id, payouts, notice_id, trouble) VALUES ($1, $2, 0, $3, $4)
         ON CONFLICT (provider_account_id, notice_id) WHERE notice_id IS NOT NULL DO UPDATE SET trouble = excluded.trouble",
    )
    .bind(Uuid::now_v7())
    .bind(account)
    .bind(notice)
    .bind(why)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// The report this notice names is in the books after all.
pub(super) async fn report_read(tx: &mut PgConnection, account: Uuid, notice: &str) -> Result<()> {
    sqlx::query("UPDATE billing.payout_report SET read_at = now() WHERE provider_account_id = $1 AND notice_id = $2 AND read_at IS NULL")
        .bind(account)
        .bind(notice)
        .execute(tx)
        .await?;
    Ok(())
}
