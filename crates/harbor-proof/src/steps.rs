//! The steps a club takes about a bill nobody paid, as its settings have them.

use anyhow::{Result, ensure};
use serde_json::{Value, json};

use crate::world::{FINANCE, World, list};

/// Charges the card again, so many days after the bill was not paid.
pub fn try_again(after_days: i64) -> Value {
    json!({ "after_days": after_days, "action": "retry", "message": null })
}

impl World {
    /// The steps as the page with the settings shows them, ready to be saved again.
    pub async fn steps(&self) -> Result<Vec<Value>> {
        let all = self.get(&format!("/v1/clubs/{}/billing", self.club)).await?;
        let steps: Vec<Value> =
            list(&all["steps"]).iter().map(|s| json!({ "after_days": s["after_days"], "action": s["action"], "message": s["message"] })).collect();
        ensure!(!steps.is_empty(), "the club has no steps: {all}");
        Ok(steps)
    }

    pub async fn save_steps(&self, steps: &[Value]) -> Result<()> {
        ensure!(self.send_steps(steps).await?, "the steps could not be saved: {steps:?}");
        let said = self.steps().await?;
        ensure!(said.len() == steps.len() && steps.iter().all(|s| said.contains(s)), "{steps:?} were saved, and the settings show {said:?}");
        Ok(())
    }

    /// Gives whether Harbor took them. It may say no to one of two who save at once.
    async fn send_steps(&self, steps: &[Value]) -> Result<bool> {
        self.post_as(FINANCE, &format!("/v1/clubs/{}/billing", self.club), json!({ "steps": steps })).await?.went()
    }

    /// Nights in which somebody saves the steps twice while the work of the night goes on. They save them
    /// once more afterwards, and the same night's work comes again.
    pub async fn nights_while_steps_are_saved(&self, nights: u32, steps: &[Value]) -> Result<()> {
        for _ in 0..nights {
            self.minutes(24 * 60)?;
            tokio::try_join!(self.nightly(), self.send_steps(steps), self.send_steps(steps))?;
            self.save_steps(steps).await?;
            self.nightly().await?;
        }
        if self.looked_after && nights > 7 { self.was_silent_for_long().await } else { Ok(()) }
    }

    /// On which days a member was asked for money, counted from the first time.
    pub async fn days_asked(&self, n: usize) -> Result<Vec<i64>> {
        let (shopper, book) = (self.shopper(n), self.book().await?);
        let days: Vec<_> = book.charges.iter().filter(|c| c.shopper == shopper).map(|c| c.at.date_naive()).collect();
        Ok(days.iter().map(|d| (*d - days[0]).num_days()).collect())
    }

    /// How often Harbor told other programs this about anybody.
    pub async fn told_in_all(&self, kind: &str) -> Result<i64> {
        let (times,): (i64,) = sqlx::query_as("SELECT count(*) FROM platform.outbox_event WHERE type = $1").bind(kind).fetch_one(&self.pool).await?;
        Ok(times)
    }
}
