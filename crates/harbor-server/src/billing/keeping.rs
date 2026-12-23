//! A card that is kept with the first payment of a membership. The payer pays once and does not come
//! back to add it. It is kept only when they read so before they paid, and only once that payment is there.

use chrono::NaiveDate;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::harbor;
use super::invoices::Payer;
use super::payments;
use crate::change::{audit, event};
use crate::developer::waiting;
use crate::error::Result;

/// A way to pay as the provider stored it.
pub(super) struct Way<'a> {
    pub token: &'a str,
    pub payer: Option<&'a str>,
    pub kind: &'a str,
    pub label: &'a str,
    pub expires_on: Option<NaiveDate>,
}

/// Whether the usual way to pay of an account can be charged at all, whatever holds it back for now.
pub(crate) const WORKS: &str = "coalesce(billing.cannot_charge(a.id, NULL, 'run'), '') NOT IN ('none', 'off', 'elsewhere', 'another', 'stop')";

/// How the provider knows a payer already.
pub(super) async fn known_as(tx: &mut PgConnection, account: Uuid, provider: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT payer_ref FROM billing.payment_method WHERE account_id = $1 AND provider = $2 AND payer_ref IS NOT NULL ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account)
    .bind(provider)
    .fetch_optional(tx)
    .await?)
}

/// Saves a way to pay for a payer, who must be held. None when it belongs to somebody else.
pub(super) async fn save(tx: &mut PgConnection, account: &Payer, provider: &str, way: &Way<'_>, usual: bool) -> Result<Option<Uuid>> {
    let theirs: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.payment_method WHERE provider = $1 AND token_ref = $2 AND account_id <> $3)")
        .bind(provider)
        .bind(way.token)
        .bind(account.id)
        .fetch_one(&mut *tx)
        .await?;
    if theirs {
        return Ok(None);
    }
    if usual {
        sqlx::query("UPDATE billing.payment_method SET is_default = false, said_default = false, version = version + 1, updated_at = now() WHERE account_id = $1 AND (is_default OR said_default)")
            .bind(account.id)
            .execute(&mut *tx)
            .await?;
    }
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO billing.payment_method AS m (id, account_id, provider, token_ref, payer_ref, kind, label, expires_on, is_default, last_four, proof, proved_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, substring($7 from '([0-9]{4})$'), 'matched', now())
         ON CONFLICT (provider, token_ref) DO UPDATE SET is_default = m.is_default OR excluded.is_default, ended_at = NULL, ended_on = NULL, finished = NULL, finished_cause = NULL, new_details = NULL,
           expires_on = excluded.expires_on, proof = 'matched', proved_at = now(), version = m.version + 1 WHERE m.account_id = $2 RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(account.id)
    .bind(provider)
    .bind(way.token)
    .bind(way.payer)
    .bind(if way.kind == "bank" { "bank" } else { "card" })
    .bind(way.label)
    .bind(way.expires_on)
    .bind(usual)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = id else { return Ok(None) };
    let actor = harbor();
    audit(tx, &actor, "payment_method.added", ("account", account.id), account.person_id, None, Some(json!({ "label": way.label, "with_id": id }))).await?;
    event(tx, &actor, "payment_method.added", ("account", account.id), 1, json!({ "payment_method_id": id })).await?;
    Ok(Some(id))
}

/// The provider says that it stored the card a payment was made with. Told twice, or before the
/// payment itself, it comes to the same.
pub(super) async fn kept(tx: &mut PgConnection, same: &[Uuid], payment_ref: &str, way: &Way<'_>) -> Result<&'static str> {
    let by_ref: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.payment WHERE provider_account_id = ANY($1) AND (provider_ref = $2 OR id = $3) LIMIT 1")
            .bind(same)
            .bind(payment_ref)
            .bind(payment_ref.parse::<Uuid>().ok())
            .fetch_optional(&mut *tx)
            .await?;
    let found = match by_ref {
        Some(id) => Some(id),
        None => waiting::pays_now(tx, same, way.payer).await?,
    };
    let Some(id) = found else { return Ok("not_needed") };
    // From here on the payment cannot arrive beside this.
    let (payer, pay) = payments::held(tx, id).await?;
    if matches!(pay.state.as_str(), "sent" | "unknown" | "pending") {
        return Ok("waiting");
    }
    let its_own = by_ref.is_some() || pay.provider_ref.as_deref() == Some(payment_ref);
    if pay.state != "paid" || pay.cause != "link" || pay.method_id.is_some() || !its_own {
        return Ok("not_needed");
    }
    let Some(agreed) = waiting::agreed_to_keep(tx, id).await? else { return Ok("not_needed") };
    // Whoever has taken the payment back does not want the card charged again.
    let taken_back: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = $1 AND state <> 'won') OR EXISTS (SELECT 1 FROM billing.payment_failure WHERE payment_id = $1 AND lifted_at IS NULL)",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if taken_back {
        return Ok("not_needed");
    }
    // They may have added another one since they paid, and that is the one they want.
    let chosen: bool =
        sqlx::query_scalar(crate::db::fixed(format!("SELECT {WORKS} FROM billing.account a WHERE a.id = $1"))).bind(payer.id).fetch_one(&mut *tx).await?;
    let provider: String = sqlx::query_scalar("SELECT provider FROM billing.payment WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    let Some(method) = save(tx, &payer, &provider, way, !chosen).await? else { return Ok("not_ours") };
    // What becomes of the payment later is then known of the card too.
    sqlx::query("UPDATE billing.payment SET method_id = $2 WHERE id = $1").bind(id).bind(method).execute(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO billing.agreement (id, account_id, payment_id, method_id, kind, how, words_version, words, came_from, browser, recorded_by, agreed_at)
         VALUES ($1, $2, $3, $4, 'card', 'link', $5, $6, $7, $8, $9, $10)",
    )
    .bind(Uuid::now_v7())
    .bind(payer.id)
    .bind(id)
    .bind(method)
    .bind(&agreed.words.version)
    .bind(&agreed.words.text)
    .bind(&agreed.given.came_from)
    .bind(&agreed.given.browser)
    .bind(json!({ "kind": "link", "id": agreed.membership_id, "name": "The payer" }))
    .bind(agreed.given.at)
    .execute(tx)
    .await?;
    Ok("taken")
}
