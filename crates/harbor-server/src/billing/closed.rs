//! What was left on the account of a closed record. Two accounts made one leave nothing on the old one, so anything there
//! means that the payer of the kept one is asked for the wrong amount. A person looks at it and moves it.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::accounts::{BillingAccount, one};
use super::invoices::{hold, limit};
use super::ledger::{self, Post, post};
use super::{debts, settings};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change};
use crate::error::{Error, Problem, Result, Sent};

#[derive(Debug, Clone, Serialize, Deserialize, FromRow, ToSchema)]
pub struct ClosedBalance {
    /// The closed account.
    pub account_id: Uuid,
    pub payer: String,
    /// The account that took it over.
    pub kept_id: Uuid,
    pub kept_payer: String,
    pub club: String,
    pub currency: String,
    /// Below zero when the kept account is asked for too much, and above it when it is asked for too little.
    pub owed_minor: i64,
}

/// Closed accounts of these clubs on which something is still owed, either way.
pub async fn left_over(db: &mut PgConnection, clubs: &[Uuid]) -> Result<Vec<ClosedBalance>> {
    let sql = "SELECT a.id AS account_id, coalesce(p.first_name || ' ' || p.last_name, 'A company') AS payer, k.id AS kept_id, coalesce(q.first_name || ' ' || q.last_name, 'A company') AS kept_payer,
         c.name AS club, a.currency::text AS currency, l.owed AS owed_minor
       FROM billing.account a JOIN billing.account k ON k.id = a.merged_into JOIN platform.club c ON c.id = a.club_id
       LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.person q ON q.id = k.person_id
       CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor), 0)::bigint AS owed FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable') l
       WHERE a.club_id = ANY($1) AND l.owed <> 0 ORDER BY club, payer, a.id";
    Ok(sqlx::query_as(sql).bind(clubs).fetch_all(db).await?)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MoveRest {
    /// What was on the closed account when you looked at it.
    pub owed_minor: i64,
}

/// Move what is left on a closed account to the one that took it over. Only a person can.
#[utoipa::path(post, path = "/v1/billing/accounts/{id}/move-rest", operation_id = "moveRest", tag = "Billing", params(("id" = Uuid, Path)), request_body = MoveRest,
    responses((status = 200, body = BillingAccount), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn move_rest(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<MoveRest>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/accounts/{id}/move-rest"));
    let tx = &mut change.tx;
    hold_both(tx, id).await?;
    let closed = hold(tx, id).await?;
    caller.need_of("billing.write", closed.club_id, "account")?;
    let kept: Option<Uuid> = sqlx::query_scalar("SELECT merged_into FROM billing.account WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
    let kept = kept.ok_or_else(|| Error::conflict("This account is open. Only what is left on a closed one can be moved."))?;
    let owed = ledger::owes(tx, id).await?;
    if owed == 0 {
        return Err(Error::conflict("Nothing is left on this account."));
    }
    if owed != body.owed_minor {
        return Err(Error::conflict("Another amount is on this account now. Load the files again and look at it once more."));
    }
    let club = settings::club(tx, closed.club_id).await?;
    limit(&caller, &club, owed.abs())?;
    let actor = caller.actor();
    let p = Post {
        club: club.id,
        kind: "rest_moved",
        source: Uuid::now_v7(),
        on: club.today,
        currency: &closed.currency,
        memo: "Left on a closed account",
        actor: &actor,
    };
    post(tx, p, &[("receivable", Some(id), -owed), ("receivable", Some(kept), owed)]).await?;
    debts::look(tx, &club, kept).await?;
    let account = one(tx, kept).await?;
    let after = json!({ "amount_minor": owed, "currency": closed.currency, "from": id });
    audit(tx, &actor, "account.rest_moved", ("account", kept), account.person_id, None, Some(after)).await?;
    let answer = Answer::new(StatusCode::OK, account.version, &account)?;
    change.finish(&app, answer).await
}

/// Holds an account and the one that took it over, in the order everybody takes accounts.
pub async fn hold_both(db: &mut PgConnection, id: Uuid) -> Result<()> {
    let mut held: Vec<Uuid> = Vec::new();
    loop {
        let both: Vec<Uuid> = sqlx::query_scalar("SELECT unnest(array_remove(ARRAY[id, merged_into], NULL)) FROM billing.account WHERE id = $1")
            .bind(id)
            .fetch_all(&mut *db)
            .await?;
        if both.iter().all(|a| held.contains(a)) {
            return Ok(());
        }
        // It can have been made one with another while this waited.
        sqlx::query("SELECT 1 FROM billing.account WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&both).execute(&mut *db).await?;
        held.extend(both);
    }
}
