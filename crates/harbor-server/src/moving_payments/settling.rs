//! What can only be settled once all the files of an import are in: which method a membership
//! names, and the days the old system billed.

use std::time::Instant;

use chrono::NaiveDate;
use harbor_core::format::HARBOR_SOURCE;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::App;
use crate::billing::owed::{Before, billed_before};
use crate::db::{Held, fixed};
use crate::error::{Error, Result};
use crate::imports::follow;

const AT_A_TIME: i64 = 500;

/// Settles what was loaded from one source. False when time ran out, and then it is done again.
pub(crate) async fn settle(app: &App, source: &str, deadline: Option<Instant>, lock: &mut Held) -> Result<bool> {
    // `harbor` is the name for what is billed here.
    let called = if source == HARBOR_SOURCE { "another Harbor" } else { source };
    let mut tx = app.pool.begin().await?;
    follow(&mut tx).await?;
    sqlx::query(
        "UPDATE memberships.membership m SET payment_method_id = x.id FROM (
           SELECT m.id AS membership, (SELECT target_id FROM platform.import_record WHERE source = $1 AND file = 'payment_methods' AND source_key = m.payment_method_was) AS id
           FROM platform.import_record r JOIN memberships.membership m ON m.id = r.target_id JOIN billing.account a ON a.id = m.account_id
           WHERE r.source = $1 AND r.file = 'memberships' AND platform.runner(m.club_id, 'memberships', a.person_id) IS DISTINCT FROM 'here') x
         WHERE m.id = x.membership AND m.payment_method_id IS DISTINCT FROM x.id",
    )
    .bind(source)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE billing.old_payment p SET method_id = m.target_id FROM platform.import_record r, platform.import_record m
         WHERE r.source = $1 AND r.file = 'payments' AND p.id = r.target_id AND m.source = $1 AND m.file = 'payment_methods' AND m.source_key = p.method_was AND p.method_id IS DISTINCT FROM m.target_id",
    )
    .bind(source)
    .execute(&mut *tx)
    .await?;
    sqlx::query("SELECT billing.forget_old_days($1, $2)").bind(source).bind(called).execute(&mut *tx).await?;
    tx.commit().await?;

    // A bill says best which days it was for. A payment without one stands for itself, and one
    // that was turned down was billed too: what is owed for it is in the balance.
    let mut after = (Uuid::nil(), NaiveDate::MIN, NaiveDate::MIN);
    loop {
        if !lock.still().await {
            return Ok(false);
        }
        let mut tx = app.pool.begin().await?;
        follow(&mut tx).await?;
        let days: Vec<(Uuid, NaiveDate, NaiveDate, String, i64)> = sqlx::query_as(
            "SELECT DISTINCT ON (membership_id, period_from, period_to) membership_id, period_from, period_to, source_key, amount_minor FROM (
               SELECT i.membership_id, i.period_from, i.period_to, r.source_key, i.amount_minor, 0 AS later FROM platform.import_record r JOIN billing.old_invoice i ON i.id = r.target_id WHERE r.source = $1 AND r.file = 'invoices'
               UNION ALL SELECT p.membership_id, p.period_from, p.period_to, r.source_key, p.amount_minor, 1 FROM platform.import_record r JOIN billing.old_payment p ON p.id = r.target_id WHERE r.source = $1 AND r.file = 'payments') x
             WHERE membership_id IS NOT NULL AND period_from IS NOT NULL AND ($2::uuid = '00000000-0000-0000-0000-000000000000' OR (membership_id, period_from, period_to) > ($2, $3, $4))
               AND (SELECT platform.runner(m.club_id, 'memberships', a.person_id) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = x.membership_id) IS DISTINCT FROM 'here'
               AND NOT EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = x.membership_id AND d.first_day = x.period_from AND d.last_day = x.period_to)
             ORDER BY membership_id, period_from, period_to, later, source_key LIMIT $5",
        )
        .bind(source)
        .bind(after.0)
        .bind((after.1 != NaiveDate::MIN).then_some(after.1))
        .bind((after.2 != NaiveDate::MIN).then_some(after.2))
        .bind(AT_A_TIME)
        .fetch_all(&mut *tx)
        .await?;
        let Some(last) = days.last() else { return Ok(true) };
        after = (last.0, last.1, last.2);
        let ids: Vec<Uuid> = days.iter().map(|d| d.0).collect();
        // Moving the paid through day along is no change somebody made in Harbor.
        let untouched: Vec<Uuid> = sqlx::query_scalar(
            "SELECT m.id FROM memberships.membership m JOIN platform.import_record r ON r.target_id = m.id AND r.source = $1 AND r.file = 'memberships' AND r.target_version = m.version WHERE m.id = ANY($2)",
        )
        .bind(source)
        .bind(&ids)
        .fetch_all(&mut *tx)
        .await?;
        for (membership_id, from, to, reference, amount_minor) in &days {
            let days = Before {
                membership_id: *membership_id,
                from: *from,
                to: *to,
                billed_by: called,
                reference: Some(reference),
                amount_minor: Some(*amount_minor),
            };
            match billed_before(&mut tx, days).await {
                // Days that were billed already are listed for a person before the switch.
                Ok(_) | Err(Error::Told(_)) => {}
                Err(e) => return Err(e),
            }
        }
        sqlx::query("UPDATE platform.import_record r SET target_version = m.version FROM memberships.membership m WHERE r.target_id = m.id AND r.source = $1 AND r.file = 'memberships' AND m.id = ANY($2)")
            .bind(source)
            .bind(&untouched)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
    }
}

/// A free period, price or freeze that a complete file no longer has was taken back there. Left
/// here, it would go on changing what the member is billed. What was changed in Harbor stays.
pub async fn taken_back(tx: &mut PgConnection, file: &str, source: &str) -> Result<()> {
    let table = match file {
        "price_changes" => "memberships.brought_price",
        "freezes" => "memberships.membership_freeze",
        _ => return Ok(()),
    };
    // A freeze that is over costs nobody anything by staying. Without it Harbor would charge for days that are past.
    let on = if file == "freezes" {
        " AND (t.ends_on IS NULL OR t.ends_on >= platform.today(m.club_id) OR NOT platform.billed_by_harbor(m.club_id, a.person_id))"
    } else {
        ""
    };
    let which = format!(
        "r.source = $1 AND r.file = $2 AND r.gone_at IS NOT NULL AND t.id = r.target_id AND m.id = t.membership_id AND a.id = m.account_id
             AND platform.runner(m.club_id, 'memberships', a.person_id) IS DISTINCT FROM 'here'
             AND NOT EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = m.id){on}"
    );
    if file == "price_changes" {
        let sql = format!(
            "SELECT t.id, t.membership_id FROM memberships.brought_price t, platform.import_record r, memberships.membership m, billing.account a WHERE {which}"
        );
        let gone: Vec<(Uuid, Uuid)> = sqlx::query_as(fixed(sql)).bind(source).bind(file).fetch_all(&mut *tx).await?;
        let (prices, memberships): (Vec<Uuid>, Vec<Uuid>) = gone.into_iter().unzip();
        crate::imports::prices::give_way(tx, &prices, &memberships).await?;
        sqlx::query("UPDATE memberships.membership SET next_on = least(next_on, platform.today(club_id)), updated_at = now() WHERE id = ANY($1)")
            .bind(memberships)
            .execute(&mut *tx)
            .await?;
    }
    let sql = format!(
        "WITH gone AS (DELETE FROM {table} t USING platform.import_record r, memberships.membership m, billing.account a WHERE {which} RETURNING t.membership_id)
         UPDATE memberships.membership SET next_on = least(next_on, platform.today(club_id)), updated_at = now() WHERE id IN (SELECT membership_id FROM gone)"
    );
    sqlx::query(fixed(sql)).bind(source).bind(file).execute(tx).await?;
    Ok(())
}
