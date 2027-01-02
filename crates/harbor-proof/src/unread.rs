//! Notices that Harbor can't read: the key for them is wrong, or somebody made them up. They wait only where functions read them, since a
//! server turns them down and the provider sends its own again.

use anyhow::{Context, Result, ensure};

use crate::bank::{Notice, letter};
use crate::world::{MERCHANT, NOTICE_KEY, World};

/// Opens nothing that the provider signs.
const WRONG: &str = "0000000000000000000000000000000000000000000000000000000000000000";

impl World {
    /// Somebody enters a key for the provider's notices, the right one or another, and every function starts anew with it.
    pub async fn enters_notice_key(&mut self, right: bool) -> Result<()> {
        self.cloud().context("only functions keep what they can't read")?.notices_need(if right { NOTICE_KEY } else { WRONG });
        self.power_cut().await?;
        self.start().await
    }

    /// How many notices wait because nobody could read them.
    pub fn unread(&self) -> Result<usize> {
        Ok(self.cloud().context("only functions keep what they can't read")?.files("notices/unread/").len())
    }

    /// Somebody who knows the address for notices sends one that they made up. It names no payment.
    pub async fn a_stranger_sends_a_notice(&self) -> Result<()> {
        let made_up = Notice {
            merchant: MERCHANT.into(),
            event: "AUTHORISATION".into(),
            psp: "MADEUP0000000001".into(),
            original: String::new(),
            reference: String::new(),
            amount: 100,
            currency: "USD".into(),
            success: true,
            method: "visa".into(),
            reason: String::new(),
            shopper: String::new(),
            stored: None,
            page: None,
            answer_by: None,
            at: self.clock.now()?,
        };
        let before = self.unread()?;
        let to = format!("{}/v1/payments/notices/{}", self.doors[0], self.provider_account);
        let said = self.http.post(to).json(&letter(&made_up, b"a key that nobody has")).send().await?;
        ensure!(said.status().as_u16() < 500, "a made up notice was answered {}", said.status());
        self.quiet().await?;
        ensure!(self.unread()? == before + 1, "the made up notice does not wait unread, so this story shows nothing");
        Ok(())
    }

    /// How often Activity says that a person went past notices nobody could read, and about which payment.
    pub async fn went_past_unread(&self, payment: &str) -> Result<i64> {
        let sql = "SELECT count(*) FROM platform.audit_log WHERE action = 'payment.unread_passed' AND subject_id = $1::uuid";
        Ok(sqlx::query_scalar(sql).bind(payment).fetch_one(&self.pool).await?)
    }
}
