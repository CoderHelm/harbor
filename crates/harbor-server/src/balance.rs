//! Money toward what somebody owes. Every way to pay a balance at a desk goes through here, so what is
//! owed is read, held and settled in one place.

use chrono::NaiveDate;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::access::Club;
use crate::error::{Error, Result};

/// One balanced transaction for the ledger.
pub struct Post<'a> {
    pub txn: Uuid,
    pub day: NaiveDate,
    pub currency: &'a str,
    pub memo: &'a str,
    pub actor: &'a Value,
}

/// Posts it. Lines of zero are left out.
pub async fn post(tx: &mut PgConnection, p: &Post<'_>, lines: &[(&str, Option<Uuid>, i64)]) -> Result<()> {
    for (code, account, amount) in lines.iter().filter(|l| l.2 != 0) {
        sqlx::query("INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
            .bind(Uuid::now_v7())
            .bind(p.txn)
            .bind(p.day)
            .bind(code)
            .bind(account)
            .bind(amount)
            .bind(p.currency)
            .bind(p.memo)
            .bind(p.actor)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// Holds the account, so two payments at once cannot settle the same balance, and refuses more than is owed.
pub async fn hold(tx: &mut PgConnection, account: Uuid, club: &Club, amount: i64) -> Result<()> {
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(account).execute(&mut *tx).await?;
    let owes: i64 =
        sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE account_id = $1 AND ledger_code = 'receivable'")
            .bind(account)
            .fetch_one(tx)
            .await?;
    if amount > owes {
        let owes = harbor_core::money::format(owes.max(0), &club.currency);
        return Err(Error::conflict(format!("They owe {owes} {}. Take no more than that.", club.currency)));
    }
    Ok(())
}

/// Settles as much of the held account as came in. `took` says where the money sits now.
pub async fn settle(tx: &mut PgConnection, p: &Post<'_>, account: Uuid, took: &[(&str, Option<Uuid>, i64)]) -> Result<()> {
    let mut lines = took.to_vec();
    lines.push(("receivable", Some(account), -took.iter().map(|t| t.2).sum::<i64>()));
    post(tx, p, &lines).await
}
