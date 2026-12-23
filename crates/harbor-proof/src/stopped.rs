//! Holds Harbor up at a moment that is over too soon to be met by luck, from the database's side.

use std::time::Duration;

use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};

use crate::world::{World, list, string};

/// What a run is about to write down.
#[derive(Clone, Copy, Debug)]
pub enum Saving {
    Bill,
    /// That a card is about to be charged.
    Charge,
    /// That the provider took the money.
    Paid,
}

impl Saving {
    fn table(self) -> &'static str {
        match self {
            Saving::Bill => "billing.invoice",
            Saving::Charge => "billing.payment",
            Saving::Paid => "billing.settlement",
        }
    }
}

/// As long as this is there, everybody can read and nobody writes.
pub struct Held(Transaction<'static, Postgres>);

impl Held {
    pub async fn let_go(self) -> Result<()> {
        Ok(self.0.rollback().await?)
    }
}

impl World {
    pub async fn hold(&self, what: Saving) -> Result<Held> {
        let mut held = self.pool.begin().await?;
        let lock = match what {
            Saving::Bill => "LOCK TABLE billing.invoice IN SHARE MODE",
            Saving::Charge => "LOCK TABLE billing.payment IN SHARE MODE",
            Saving::Paid => "LOCK TABLE billing.settlement IN SHARE MODE",
        };
        sqlx::query(lock).execute(&mut *held).await?;
        Ok(Held(held))
    }

    /// The connections that wait to write it down. There is at least one.
    pub async fn who_waits(&self, what: Saving) -> Result<Vec<i32>> {
        for _ in 0..450 {
            let waiting: Vec<(i32,)> = sqlx::query_as(
                "SELECT DISTINCT pid FROM pg_locks WHERE NOT granted AND relation = to_regclass($1) AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            )
            .bind(what.table())
            .fetch_all(&self.pool)
            .await?;
            if !waiting.is_empty() {
                return Ok(waiting.into_iter().map(|w| w.0).collect());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("nobody came to the point of saving this: {what:?}")
    }

    /// The database hangs up on them. Harbor itself goes on.
    pub async fn hang_up(&self, on: &[i32]) -> Result<()> {
        sqlx::query("SELECT pg_terminate_backend(pid) FROM unnest($1::int[]) pid").bind(on).execute(&self.pool).await?;
        Ok(())
    }

    /// Staff press Go back while Harbor is held up, and it goes on once they went or were told no. Gives whether they went.
    pub async fn goes_back_meanwhile(&self, held: Held) -> Result<bool> {
        let turn = self.last_turn()?;
        let release = async {
            for _ in 0..150 {
                let (went,): (bool,) =
                    sqlx::query_as("SELECT EXISTS (SELECT 1 FROM platform.move_turn WHERE id = $1::uuid AND state IN ('returning', 'back'))")
                        .bind(turn)
                        .fetch_one(&self.pool)
                        .await?;
                if went {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            held.let_go().await
        };
        Ok(tokio::try_join!(self.ask_to_give_back(), release)?.0)
    }

    /// A run ends, or stands still and says why. When its work was lost, the regular work takes it up again
    /// first, and that leaves a charge alone for ten minutes, since its answer may be on its way.
    pub async fn ends_or_says_why(&self, run: &str) -> Result<Value> {
        let path = format!("/v1/billing/runs/{run}");
        for tries in 0..3 {
            for _ in 0..300 {
                let now = self.get(&path).await?;
                match string(&now, "/state").as_str() {
                    "done" => return Ok(now),
                    "paused" => return self.says_why(run, now).await,
                    _ => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
            if tries < 2 {
                self.minutes(11)?;
                self.regular_work().await?;
            }
        }
        bail!("the run neither ends nor says why, and nobody works on it: {}", self.get(&path).await?)
    }

    /// A run that has billed its first few pauses for somebody to look, and each of them says what became of it.
    async fn says_why(&self, run: &str, now: Value) -> Result<Value> {
        let page = self.get(&format!("/v1/billing/runs/{run}/items?limit=200")).await?;
        let begun: Vec<&Value> = list(&page["items"]).iter().filter(|i| i["state"] != "new").collect();
        let left_in_the_middle = begun.iter().any(|i| i["state"] == "invoiced" || i["state"] == "charging");
        let told = !begun.is_empty() && begun.iter().all(|i| i["state"] == "paid" || i["note"].is_string());
        ensure!(now["failure"].is_string() || (told && !left_in_the_middle), "the run is paused and does not say why: {now}, {begun:?}");
        Ok(now)
    }

    /// Staff let a run go on until it has ended, or Harbor says that it may not.
    pub async fn is_taken_up_again(&self, run: &str) -> Result<()> {
        for _ in 0..3 {
            if self.ends_or_says_why(run).await?["state"] == "done" {
                return Ok(());
            }
            self.act(run, json!({ "action": "resume" })).await?;
        }
        ensure!(self.ends_or_says_why(run).await?["state"] == "done", "somebody let the run go on three times, and it does not end");
        Ok(())
    }
}
