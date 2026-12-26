//! What makes a charge wrong is pressed while the request for it is out.

use anyhow::{Context, Result};
use serde_json::json;

use crate::world::{FINANCE, Reply, World, string};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Instead {
    /// With `how` they brought it.
    ByHand(&'static str),
    CreditNote,
    /// Somebody asked for it before, and somebody else approves it now.
    WriteOff,
}

/// One press that settles a bill without the card, and says that it knows of the charge where that can be said.
pub struct Other {
    pub instead: Instead,
    pub amount: i64,
    pub bill: String,
    key: String,
    asked: Option<String>,
}

impl World {
    pub async fn prepares(&self, n: usize, instead: Instead, amount: i64, bill: &str) -> Result<Other> {
        let mut asked = None;
        if instead == Instead::WriteOff {
            let debt = string(&self.debt(n).await?, "/id");
            self.post_as(FINANCE, &format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "They moved away" })).await?.done()?;
            asked = Some(self.debt(n).await?["write_off"]["id"].as_str().context("nobody is shown to have asked")?.to_string());
        }
        Ok(Other { instead, amount, bill: bill.into(), key: Self::fresh_key().1, asked })
    }

    /// The same press with the same key each time.
    pub async fn settles(&mut self, n: usize, press: &Other) -> Result<Reply> {
        let (who, path, body) = match press.instead {
            Instead::ByHand(how) => (
                FINANCE,
                "/v1/payments".to_string(),
                json!({ "account_id": self.account(n), "amount_minor": press.amount, "how": how, "reference": "1044", "invoice_id": press.bill, "even_if_open": true }),
            ),
            Instead::CreditNote => (FINANCE, format!("/v1/invoices/{}/credit", press.bill), json!({ "reason": "Agreed with the manager" })),
            Instead::WriteOff => {
                let asked = press.asked.as_deref().context("nobody asked for it")?;
                (FINANCE + 1, format!("/v1/billing/write-offs/{asked}"), json!({ "approve": true }))
            }
        };
        let said = self.send(who, "POST", &path, &[("idempotency-key", press.key.clone())], Some(body)).await?;
        self.quiet().await?;
        if said.status < 300 {
            match press.instead {
                Instead::ByHand(_) => self.told[n].hand_in += press.amount,
                Instead::CreditNote => self.told[n].owed_besides -= press.amount,
                Instead::WriteOff => self.told[n].forgiven += press.amount,
            }
        }
        Ok(said)
    }
}
