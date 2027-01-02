//! Longer work that somebody asked for once: a price increase for everybody on a plan, and a copy of everything.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};

use crate::person::Press;
use crate::world::{FINANCE, PRICE, World, number, string};

pub const MORE: i64 = 700;

/// Far enough ahead that nothing in a story is billed with it.
const FROM: &str = "2031-12-01";

/// Nobody is taken for lost before that.
const STILL: i64 = 6;

/// As long as this is there, whoever comes to it waits.
pub struct InTheWay(Transaction<'static, Postgres>);

impl InTheWay {
    pub(crate) fn new(held: Transaction<'static, Postgres>) -> Self {
        Self(held)
    }

    pub async fn goes(self) -> Result<()> {
        Ok(self.0.rollback().await?)
    }
}

impl World {
    /// Whoever raises the prices waits at the second member. Writing something that only points at the member goes on.
    pub async fn stands_at_the_second_member(&self) -> Result<InTheWay> {
        let mut tx = self.pool.begin().await?;
        // A row that is skipped would be held as well, so the second one is looked up first.
        let sql = "SELECT 1 FROM memberships.membership WHERE id = (SELECT id FROM memberships.membership ORDER BY id OFFSET 1 LIMIT 1) FOR NO KEY UPDATE";
        let held = sqlx::query(sql).execute(&mut *tx).await?;
        ensure!(held.rows_affected() == 1, "there is no second member");
        Ok(InTheWay(tx))
    }

    /// Whoever writes a copy of everything waits at the notes.
    pub async fn stands_at_the_notes(&self) -> Result<InTheWay> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("LOCK TABLE people.person_note IN ACCESS EXCLUSIVE MODE").execute(&mut *tx).await?;
        Ok(InTheWay(tx))
    }

    /// The connections that wait for somebody else's lock. There is at least one.
    pub async fn who_is_held_up(&self) -> Result<Vec<i32>> {
        for _ in 0..450 {
            let sql = "SELECT pid FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
            let waits: Vec<i32> = sqlx::query_scalar(sql).fetch_all(&self.pool).await?;
            if !waits.is_empty() {
                return Ok(waits);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("nobody came to where they would be held up")
    }

    /// Somebody waits at the second member, and only the first one has the new price.
    pub async fn is_in_the_middle_of(&self, increase: &str) -> Result<()> {
        let waits = self.who_is_held_up().await?;
        let now = self.increase(increase).await?;
        ensure!(waits.len() == 1 && now["done"] == 1, "one is to be done while one waits at the second, and {} wait: {now}", waits.len());
        Ok(())
    }

    /// The power goes while somebody is held up, and the database finds that out before anything runs again.
    pub async fn is_cut_off_there(&mut self) -> Result<()> {
        let waits = self.who_is_held_up().await?;
        self.power_cut().await?;
        self.hang_up(&waits).await.map(drop)
    }

    /// A person raises the price of everybody on the plan. Gives the increase.
    pub async fn raises_everybody(&self) -> Result<String> {
        let plan: uuid::Uuid = sqlx::query_scalar("SELECT id FROM catalog.plan").fetch_one(&self.pool).await?;
        let ask = json!({ "plan_id": plan, "effective_on": FROM, "how": "by", "amount": MORE, "own_prices": true, "reason": "Yearly review" });
        let draft = self.at_the_desk("/v1/price-increases", ask).await?.done()?;
        ensure!(number(&draft, "/waiting") == self.members.len() as i64, "not everybody is in it, so this story shows nothing: {draft}");
        let id = string(&draft, "/id");
        let who = self.sign_in().await?;
        self.press(&who, &self.goes_on_with(&id).await?).await?.done()?;
        Ok(id)
    }

    pub async fn increase(&self, id: &str) -> Result<Value> {
        self.send(FINANCE, "GET", &format!("/v1/price-increases/{id}"), &[], None).await?.done()
    }

    /// The button that begins an increase, or goes on with it, as somebody sees it now.
    pub async fn goes_on_with(&self, id: &str) -> Result<Press> {
        Ok(Press::as_seen(format!("/v1/price-increases/{id}/commit"), number(&self.increase(id).await?, "/version"), json!({})))
    }

    /// Nobody presses anything. The regular work looks once a minute, and leaves alone for five what somebody may still be at.
    pub async fn long_work_ends(&self, path: &str) -> Result<Value> {
        for _ in 0..3 {
            for _ in 0..90 {
                let now = self.send(FINANCE, "GET", path, &[], None).await?.done()?;
                if string(&now, "/state") == "done" {
                    return Ok(now);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            self.minutes(STILL)?;
        }
        bail!("nobody went on with it: {}", self.send(FINANCE, "GET", path, &[], None).await?.body)
    }

    /// Long enough for the regular work of both servers to look at it once more.
    pub async fn is_left_alone_for_a_while(&self) -> Result<()> {
        self.minutes(STILL)?;
        tokio::time::sleep(Duration::from_secs(90)).await;
        Ok(())
    }

    /// Everybody got the new price once, all of them the same, and other programs were told once about each.
    pub async fn each_was_raised_once(&self, id: &str) -> Result<()> {
        let raised: Vec<(i64, i64, i64)> = sqlx::query_as(
            "SELECT count(c.id), coalesce(min((c.details ->> 'amount_minor')::bigint), 0),
                (SELECT count(*) FROM platform.outbox_event e WHERE e.type = 'membership.change_made' AND e.subject_id = m.id)
             FROM memberships.membership m LEFT JOIN memberships.membership_change c ON c.membership_id = m.id AND c.kind = 'price' GROUP BY m.id",
        )
        .fetch_all(&self.pool)
        .await?;
        ensure!(raised == vec![(1, PRICE + MORE, 1); self.members.len()], "how often each was raised, to what, and how often that was told: {raised:?}");
        let now = self.increase(id).await?;
        ensure!(number(&now, "/done") == self.members.len() as i64 && now["stands_still"].is_null(), "the increase says something else: {now}");
        Ok(())
    }

    pub async fn long_work_stands_still(&self, id: &str) -> Result<()> {
        for _ in 0..90 {
            let now = self.increase(id).await?;
            if let Some(why) = now["stands_still"].as_str() {
                ensure!(!why.is_empty() && string(&now, "/state") == "scheduling", "nobody can read what to do: {now}");
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        bail!("nobody is told that it stands still: {}", self.increase(id).await?)
    }

    pub async fn asks_for_a_copy(&self) -> Result<String> {
        let said = self.at_the_desk("/v1/exports", json!({})).await?.done()?;
        said["id"].as_str().map(str::to_string).context("the copy has no number")
    }
}
