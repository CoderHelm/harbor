//! What makes a charge wrong is pressed while the request for it is out.

use anyhow::{Context, Result, ensure};
use serde_json::json;

use crate::world::{FINANCE, Reply, World, string};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Instead {
    /// With `how` they brought it.
    ByHand(&'static str),
    CreditNote,
    /// One that the member next to them bought and paid.
    GiftCard,
    /// It is in the bank already, and staff say whose it is.
    Deposit,
    /// Somebody asked for it before, and somebody else approves it now.
    WriteOff,
}

/// One press that settles a bill without the card, and says that it knows of the charge where that can be said.
pub struct Other {
    pub instead: Instead,
    pub amount: i64,
    pub bill: String,
    key: String,
    /// The code of the gift card, the money in the bank, or what was asked for before.
    with: Option<String>,
    /// They say that more is meant than is owed.
    more: bool,
}

impl Other {
    /// The same once more, by somebody who was asked and says yes.
    pub fn more_is_meant(&mut self) {
        (self.more, self.key) = (true, World::fresh_key().1);
    }
}

const GIVER: usize = 1;

impl World {
    pub async fn prepares(&mut self, n: usize, instead: Instead, amount: i64, bill: &str) -> Result<Other> {
        let with = match instead {
            Instead::ByHand(_) | Instead::CreditNote => None,
            Instead::GiftCard => {
                let (code, _) = self.sell_gift_card(GIVER, amount).await?;
                ensure!(self.cash(GIVER, amount).await?, "the gift card could not be paid");
                Some(code)
            }
            Instead::Deposit => {
                let came = json!({ "club_id": self.club, "kind": "wire", "amount_minor": amount, "received_on": self.today()?, "payment_ids": [] });
                Some(string(&self.at_the_desk("/v1/billing/deposits", came).await?.done()?, "/id"))
            }
            Instead::WriteOff => {
                let debt = string(&self.debt(n).await?, "/id");
                self.post_as(FINANCE, &format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "They moved away" })).await?.done()?;
                Some(self.debt(n).await?["write_off"]["id"].as_str().context("nobody is shown to have asked")?.to_string())
            }
        };
        Ok(Other { instead, amount, bill: bill.into(), key: Self::fresh_key().1, with, more: false })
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
            Instead::GiftCard => (
                FINANCE,
                format!("/v1/billing/accounts/{}/gift-card", self.account(n)),
                json!({ "code": press.with, "even_if_open": true, "more_than_owed": press.more }),
            ),
            Instead::Deposit => {
                let there = press.with.as_deref().context("no money is in the bank")?;
                (FINANCE, format!("/v1/billing/deposits/{there}/match"), json!({ "account_id": self.account(n) }))
            }
            Instead::WriteOff => {
                let asked = press.with.as_deref().context("nobody asked for it")?;
                (FINANCE + 1, format!("/v1/billing/write-offs/{asked}"), json!({ "approve": true }))
            }
        };
        let said = self.send(who, "POST", &path, &[("idempotency-key", press.key.clone())], Some(body)).await?;
        self.quiet().await?;
        if said.status < 300 {
            match press.instead {
                Instead::ByHand(_) | Instead::Deposit => self.told[n].hand_in += press.amount,
                Instead::GiftCard => {
                    self.told[n].gifts_used += press.amount;
                    self.told[GIVER].gifts_spent += press.amount;
                }
                Instead::CreditNote => self.told[n].owed_besides -= press.amount,
                Instead::WriteOff => self.told[n].forgiven += press.amount,
            }
        }
        Ok(said)
    }

    /// A person who has just signed in takes cash beside a payment that can still come, and says why.
    pub async fn cash_with_a_reason(&mut self, n: usize, amount: i64) -> Result<Reply> {
        let what = json!({ "account_id": self.account(n), "amount_minor": amount, "how": "cash", "open_reason": "They stand here with the money" });
        let said = self.at_the_desk("/v1/payments", what).await?;
        self.told[n].hand_in += if said.status < 300 { amount } else { 0 };
        Ok(said)
    }
}
