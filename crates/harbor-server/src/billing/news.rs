//! What a provider said while nobody heard it. Its own list of news is read every hour, and what is found there goes the
//! same way as a notice that arrived.

use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use super::payments::{Heard, Taken, Until, is_ours, provider_account, question, same_place, send, take_notice};
use super::provider::{About, Answer as Said, BY_LOOKING, Lists, Missed, Notice, What};
use crate::app::App;
use crate::error::{Error, Result};

/// News can come into the list late, so the last day is read once more.
const AGAIN: Duration = Duration::days(1);
/// Stripe keeps its news for this long.
const KEPT: Duration = Duration::days(30);
/// The lists of disputes and fraud reports are read once a day.
const A_DAY: Duration = Duration::hours(20);

/// Asks each account at Stripe once, however many clubs share it. An account that is off is still asked for a while,
/// because a payment can be disputed long after it was taken.
pub async fn look(app: &App) -> Result<()> {
    let places: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT ON (a.key_name) a.id FROM billing.provider_account a WHERE a.provider = 'stripe'
           AND (a.state = 'on' OR EXISTS (SELECT 1 FROM billing.payment p WHERE p.club_id = a.club_id AND p.provider_account_id = a.id AND p.created_at > now() - interval '120 days'))
         ORDER BY a.key_name, a.state = 'on' DESC, a.id",
    )
    .fetch_all(&app.pool)
    .await?;
    let mut left = 0;
    for id in places {
        if let Err(e) = look_at(app, id).await {
            tracing::error!(account = %id, error = %e, "the news of a payment provider could not be asked for");
            left += 1;
        }
    }
    let quiet: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM billing.provider_account a LEFT JOIN billing.provider_look l ON l.provider = a.provider AND l.key_name = a.key_name
         WHERE a.state = 'on' AND (billing.silent(a.id) OR (l.failure IS NOT NULL AND coalesce(l.worked_at, l.created_at) < now() - interval '3 hours'))",
    )
    .fetch_all(&app.pool)
    .await?;
    if left == 0 && quiet.is_empty() {
        return Ok(());
    }
    Err(Error::Broken(anyhow::anyhow!("payment providers that say nothing or cannot be asked: {left} and {quiet:?}")))
}

async fn look_at(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let account = provider_account(&mut tx, id).await?;
    sqlx::query("INSERT INTO billing.provider_look (provider, key_name) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(&account.provider)
        .bind(&account.key_name)
        .execute(&mut *tx)
        .await?;
    let same = same_place(&mut tx, id).await?;
    let (read_to, listed_to, connected): (Option<DateTime<Utc>>, Option<DateTime<Utc>>, DateTime<Utc>) = sqlx::query_as(
        "SELECT read_to, listed_to, (SELECT min(created_at) FROM billing.provider_account WHERE id = ANY($3)) FROM billing.provider_look WHERE provider = $1 AND key_name = $2",
    )
    .bind(&account.provider)
    .bind(&account.key_name)
    .bind(&same)
    .fetch_one(&mut *tx)
    .await?;
    let until = Utc::now();
    let since = read_to.map_or(connected, |t| t - AGAIN).max(until - KEPT);
    // Payments are not looked for here, so their notices are not worth sending along.
    let known: Vec<String> = sqlx::query_scalar(
        "SELECT notice_id FROM billing.provider_notice WHERE provider_account_id = ANY($1) AND received_at > $2 AND kind NOT LIKE 'payment\\_intent.%' ORDER BY notice_id",
    )
    .bind(&same)
    .bind(since - Duration::hours(1))
    .fetch_all(&mut *tx)
    .await?;
    let lists = if listed_to.is_none_or(|t| t < until - A_DAY) {
        let open: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT regexp_replace(d.provider_ref, '(-second)+$', '') FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id
             WHERE p.provider_account_id = ANY($1) AND d.state = 'open' AND d.provider_ref NOT LIKE '%:%' ORDER BY 1",
        )
        .bind(&same)
        .fetch_all(&mut *tx)
        .await?;
        Some(Lists { since: listed_to.map_or(connected, |t| t - AGAIN), open })
    } else {
        None
    };
    let ask = question(&mut tx, &account, "missed", id, What::Missed(Missed { since, until, first: read_to.is_none(), known, lists })).await?;
    tx.commit().await?;
    send(app, ask).await
}

/// Takes what was found like any notice. Only when all of it was read and written down does the next look begin later.
pub(super) async fn found(app: &App, h: &Heard, asked: &Missed, until: Until) -> Result<Taken> {
    let account = h.ask.provider_account;
    let (news, more, mut failed) = match &h.said {
        Said::Missed { news, more, failed } => (news.as_slice(), *more, failed.clone()),
        Said::Refused { why, .. } | Said::Unknown { why } => (&[][..], false, Some(why.clone())),
        _ => (&[][..], false, Some("The provider gave another answer than the one that was asked for.".into())),
    };
    if !each(app, account, news, asked.first, until).await? {
        failed.get_or_insert_with(|| "Some of it could not be written down.".into());
    }
    let whole = failed.is_none() && !more;
    let mut tx = app.pool.begin().await?;
    sqlx::query(
        "UPDATE billing.provider_look l SET failure = $2, updated_at = now(), worked_at = CASE WHEN $2 IS NULL THEN now() ELSE l.worked_at END,
           read_to = CASE WHEN $3 THEN greatest(l.read_to, $4) ELSE l.read_to END, listed_to = CASE WHEN $3 AND $5 THEN greatest(l.listed_to, $4) ELSE l.listed_to END
         FROM billing.provider_account a WHERE a.id = $1 AND l.provider = a.provider AND l.key_name = a.key_name",
    )
    .bind(account)
    .bind(&failed)
    .bind(whole)
    .bind(asked.until)
    .bind(asked.lists.is_some())
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE billing.provider_ask SET answer = $2, note = $3, answered_at = now() WHERE id = $1")
        .bind(h.ask.id)
        .bind(if whole { "missed" } else { "unknown" })
        .bind(&failed)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Taken::Recorded)
}

/// Takes everything that was found. Trouble with one keeps no other waiting. Says whether all of it was written down.
/// An account can serve another system too. Harbor never took those payments, so with `ours_only` what is about them is only
/// counted. It is read again when a payment turns out to be Harbor's after all.
pub(super) async fn each(app: &App, account: Uuid, news: &[Notice], ours_only: bool, until: Until) -> Result<bool> {
    let mut whole = true;
    for notice in news {
        let looked = notice.id.starts_with(BY_LOOKING);
        if (ours_only || looked) && !is_ours(&mut *app.pool.acquire().await?, account, notice).await? {
            let about = matches!(notice.about, About::Dispute { .. } | About::Warned { .. }).then(|| serde_json::to_value(&notice.about)).transpose()?;
            sqlx::query(
                "INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, found, about) VALUES ($1, $2, $3, 'left_out', true, $4) ON CONFLICT DO NOTHING",
            )
            .bind(account)
            .bind(notice.id.chars().take(200).collect::<String>())
            .bind(notice.kind.chars().take(100).collect::<String>())
            .bind(about)
            .execute(&app.pool)
            .await?;
        } else if let Err(e) = until.written(|wait| Box::pin(take_notice(app, account, notice, true, wait, until))).await {
            tracing::error!(%account, error = %e, "news that was found could not be written down");
            whole = false;
        }
    }
    Ok(whole)
}
