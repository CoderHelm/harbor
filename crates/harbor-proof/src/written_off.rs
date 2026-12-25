//! A club gives up on a debt, and later takes the bill itself off.

use anyhow::{Context, Result, ensure};
use serde_json::json;

use crate::world::{FINANCE, Reply, World, number, string};

/// How a payer stands. Every story here has one, so all that the club wrote off was theirs.
#[derive(Debug, PartialEq)]
pub struct Stands {
    pub owes: i64,
    pub credit: i64,
    pub written_off: i64,
}

impl World {
    pub async fn stands(&self, n: usize) -> Result<Stands> {
        let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
        let (uneven,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM (SELECT 1 FROM billing.ledger_entry GROUP BY txn_id, currency HAVING sum(amount_minor) <> 0) t")
                .fetch_one(&self.pool)
                .await?;
        ensure!(uneven == 0, "{uneven} entries in Harbor's ledger do not come out even");
        let (written_off,): (i64,) = sqlx::query_as("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE ledger_code = 'write_offs'")
            .fetch_one(&self.pool)
            .await?;
        Ok(Stands { owes: number(&account, "/owes_minor"), credit: number(&account, "/credit_minor"), written_off })
    }

    /// One at the desk asks to give up on all that a member still owes, and the other approves it.
    pub async fn writes_off(&mut self, n: usize) -> Result<()> {
        let before = self.stands(n).await?;
        ensure!(before.owes > 0, "nothing is owed, so nothing can be written off: {before:?}");
        let debt = string(&self.debt(n).await?, "/id");
        self.post_as(FINANCE, &format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "They moved away" })).await?.done()?;
        let asked = self.debt(n).await?["write_off"]["id"].as_str().context("nobody is shown to have asked")?.to_string();
        self.post_as(FINANCE + 1, &format!("/v1/billing/write-offs/{asked}"), json!({ "approve": true })).await?.done()?;
        self.told[n].forgiven += before.owes;
        let now = self.stands(n).await?;
        ensure!(
            now == Stands { owes: 0, credit: before.credit, written_off: before.written_off + before.owes },
            "it was written off, and they stand at {now:?}"
        );
        Ok(())
    }

    /// Staff take this much off a bill with a credit note, or all of it.
    pub async fn takes_off(&mut self, n: usize, bill: &str, amount: Option<i64>) -> Result<Reply> {
        let said = self.at_the_desk(&format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": amount, "reason": "Agreed with the manager" })).await?;
        if amount.is_none() && said.status < 300 {
            self.told[n].forgiven = self.told[n].monthly;
        }
        Ok(said)
    }
}
