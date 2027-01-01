//! An update of Harbor's functions on AWS that stands still in the middle, or fails there. One database user changes the
//! tables and another runs Harbor, and the release from before goes on working until the new one takes over.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::body::Bytes;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use tokio::task::JoinHandle;

use crate::bank::Event;
use crate::world::{Member, Reply, World};

/// The lock an update waits for while a story holds it.
const STANDS: i64 = 40_077;
/// The same while the update brings the rules of the clocks into the database, which it does after its last step.
const CLOCKS: i64 = 40_078;
/// What the database says when the last step is to fail.
pub const FAILS: &str = "a story breaks the last step on purpose";
/// What the database says when the rules of the clocks are not to be saved.
pub const NO_CLOCKS: &str = "a story breaks the rules of the clocks on purpose";
/// Everything that runs Harbor. Only the function that changes the tables is of the new release.
const PROGRAM: &[&str] = &["api", "worker", "payments"];
const ALL: &[&str] = &["migrate", "api", "worker", "payments"];

/// The last database step of this release.
fn last_step() -> Result<i64> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../harbor-server/migrations");
    let mut last = 0;
    for file in std::fs::read_dir(folder).with_context(|| format!("listing {folder}"))? {
        let name = file?.file_name().to_string_lossy().into_owned();
        last = last.max(name.split('_').next().unwrap_or_default().parse().with_context(|| format!("{name} has no number"))?);
    }
    Ok(last)
}

/// An update that has made every step and has not ended yet.
pub struct Standing {
    update: JoinHandle<Result<Bytes>>,
    holds: PgConnection,
}

/// A press that nobody has answered yet.
pub struct Pressed(JoinHandle<reqwest::Result<reqwest::Response>>);

impl Pressed {
    pub async fn answer(self) -> Result<Reply> {
        let said = self.0.await??;
        let status = said.status().as_u16();
        Ok(Reply { to: "POST /v1/payments".into(), status, body: said.json().await.unwrap_or(Value::Null) })
    }
}

impl World {
    /// A club on AWS under the release from before. It pays through Stripe.
    pub async fn open_under_the_older_functions(members: Vec<Member>) -> Result<Self> {
        let mut w = Self::made(members, None).await?;
        w.cloud().context("the functions were not started")?.of_before(ALL);
        w.pays_through_stripe().await?;
        w.older = true;
        w.settle_in().await?;
        Ok(w)
    }

    /// Staff charge a member. The provider has taken the money and answers when it is told to.
    pub async fn charge_without_an_answer(&self, n: usize, amount: i64) -> Result<Pressed> {
        let from = self.now()?;
        self.bank(Event::AnswersWait { on: true }).await?;
        let what = json!({ "account_id": self.account(n), "amount_minor": amount, "how": "stored" });
        let ask = self
            .ask(0, "POST", "/v1/payments")?
            .header("cookie", self.signed_in(0).await?)
            .header("x-harbor-request", "1")
            .header("idempotency-key", uuid::Uuid::new_v4().to_string());
        let press = tokio::spawn(ask.json(&what).send());
        for _ in 0..200 {
            if !self.asked_since(n, from).await?.is_empty() {
                return Ok(Pressed(press));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::bail!("the provider was not asked, so nothing waits for its answer")
    }

    /// The new release has made every step in the database, and stands right before it ends. The release from before works on.
    pub async fn an_update_stands_at_its_end(&self) -> Result<Standing> {
        let cloud = self.cloud().context("the functions were not started")?;
        // Whoever signs in starts Harbor's own command, which would wait behind the update.
        self.signed_in(0).await?;
        let last = last_step()?;
        self.at_a_step(
            &format!("AFTER UPDATE ON _sqlx_migrations FOR EACH ROW WHEN (NEW.version = {last})"),
            &format!("PERFORM pg_advisory_xact_lock({STANDS})"),
        )
        .await?;
        let mut holds = self.pool.acquire().await?.detach();
        sqlx::query("SELECT pg_advisory_lock($1)").bind(STANDS).execute(&mut holds).await?;
        cloud.of_before(PROGRAM);
        let update = tokio::spawn(async move { cloud.invoke("migrate", &json!({})).await });
        self.it_waits_for(STANDS, Standing { update, holds }).await
    }

    async fn it_waits_for(&self, lock: i64, standing: Standing) -> Result<Standing> {
        for _ in 0..1200 {
            let (waits,): (bool,) =
                sqlx::query_as("SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND NOT granted AND classid = 0 AND objid::bigint = $1)")
                    .bind(lock)
                    .fetch_one(&self.pool)
                    .await?;
            if waits {
                return Ok(standing);
            }
            ensure!(!standing.update.is_finished(), "the update ended and stood nowhere: {:?}", standing.update.await?.map(|b| b.len()));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        anyhow::bail!("the update did not come to where it was to stand in two minutes")
    }

    /// The update has written the rules of the clocks, also at the club, and stands right before it saves them.
    pub async fn an_update_stands_at_the_clocks(&self) -> Result<Standing> {
        let mut standing = self.an_update_stands_at_its_end().await?;
        self.the_clocks_are_to_change(&format!("PERFORM pg_advisory_xact_lock({CLOCKS})")).await?;
        sqlx::query("SELECT pg_advisory_lock($1)").bind(CLOCKS).execute(&mut standing.holds).await?;
        sqlx::query("SELECT pg_advisory_unlock($1)").bind(STANDS).execute(&mut standing.holds).await?;
        let standing = self.it_waits_for(CLOCKS, standing).await?;
        ensure!(self.older_clocks().await?, "the rules of the clocks were saved before the update stood still");
        Ok(standing)
    }

    /// The clocks are saved, and with them the update ends.
    pub async fn the_clocks_are_saved(&mut self, mut standing: Standing) -> Result<()> {
        sqlx::query("SELECT pg_advisory_unlock($1)").bind(CLOCKS).execute(&mut standing.holds).await?;
        standing.update.await?.context("the update after it stood still at the clocks")?;
        self.the_clocks_have_changed().await?;
        self.the_new_release_takes_over().await
    }

    /// Every step is made, and then the rules of the clocks cannot be saved.
    pub async fn an_update_fails_at_the_clocks(&self) -> Result<()> {
        let mut standing = self.an_update_stands_at_its_end().await?;
        self.the_clocks_are_to_change(&format!("RAISE EXCEPTION '{NO_CLOCKS}'")).await?;
        sqlx::query("SELECT pg_advisory_unlock($1)").bind(STANDS).execute(&mut standing.holds).await?;
        let said = standing.update.await?;
        let (steps, last) = (self.newest_step().await?, last_step()?);
        ensure!(said.is_err() && steps == last && self.older_clocks().await?, "the update was to fail after step {last}, came to {steps}, and said {said:?}");
        Ok(())
    }

    /// The same update once more, and now the rules of the clocks can be saved.
    pub async fn the_clocks_are_saved_after_all(&mut self) -> Result<()> {
        self.the_update_is_repeated().await?;
        self.the_clocks_have_changed().await
    }

    /// The rules in the database lack the last change of the club's clock, so the update has something to write at the club too.
    /// `then` happens when everything about the clocks is written and before it is saved.
    async fn the_clocks_are_to_change(&self, then: &str) -> Result<()> {
        let sql = format!(
            "UPDATE platform.zone SET moments = trim_array(moments, 1), offsets = trim_array(offsets, 1) WHERE release = '' AND cardinality(moments) > 0;
             UPDATE platform.club SET time_zone = time_zone;
             CREATE FUNCTION public.at_the_clocks() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN {then}; RETURN NULL; END $$;
             CREATE CONSTRAINT TRIGGER at_the_clocks AFTER INSERT OR UPDATE ON platform.zone DEFERRABLE INITIALLY DEFERRED
               FOR EACH ROW WHEN (NEW.release <> '') EXECUTE FUNCTION public.at_the_clocks();"
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&self.pool).await.context("standing in the way of the clocks")?;
        Ok(())
    }

    /// Whether the rules in the database are still those from before the update.
    async fn older_clocks(&self) -> Result<bool> {
        let sql = "SELECT NOT EXISTS (SELECT 1 FROM platform.zone WHERE release <> '')";
        Ok(sqlx::query_scalar(sql).fetch_one(&self.pool).await?)
    }

    /// Without this a story could be green because the update never came to the clocks.
    async fn the_clocks_have_changed(&self) -> Result<()> {
        let sql = "SELECT count(*), count(*) FILTER (WHERE z.release <> '' AND z.moments = c.zone_moments AND z.offsets = c.zone_offsets AND cardinality(z.moments) > 0)
                   FROM platform.club c LEFT JOIN platform.zone z ON z.name = c.time_zone";
        let (clubs, right): (i64, i64) = sqlx::query_as(sql).fetch_one(&self.pool).await?;
        ensure!(clubs > 0 && clubs == right, "of {clubs} clubs {right} have the rules of the clocks that came with the update");
        Ok(())
    }

    /// The update comes to its end, and the new release takes over.
    pub async fn the_update_ends(&mut self, mut standing: Standing) -> Result<()> {
        sqlx::query("SELECT pg_advisory_unlock($1)").bind(STANDS).execute(&mut standing.holds).await?;
        standing.update.await?.context("the update after it stood still")?;
        self.the_new_release_takes_over().await
    }

    /// The last step of the update cannot be made, all others are, and the release from before works on.
    pub async fn an_update_fails_at_its_last_step(&self) -> Result<()> {
        let cloud = self.cloud().context("the functions were not started")?;
        let last = last_step()?;
        self.at_a_step(&format!("BEFORE INSERT ON _sqlx_migrations FOR EACH ROW WHEN (NEW.version = {last})"), &format!("RAISE EXCEPTION '{FAILS}'")).await?;
        let before = self.newest_step().await?;
        cloud.of_before(PROGRAM);
        let said = cloud.invoke("migrate", &json!({})).await;
        let after = self.newest_step().await?;
        ensure!(
            said.is_err() && after > before && after < last,
            "the update was to fail at step {last}, came from step {before} to {after}, and said {said:?}"
        );
        Ok(())
    }

    /// The same update once more, and this time nothing is in its way.
    pub async fn the_update_is_repeated(&mut self) -> Result<()> {
        sqlx::raw_sql("DROP FUNCTION public.at_a_step CASCADE; DROP FUNCTION IF EXISTS public.at_the_clocks CASCADE").execute(&self.pool).await?;
        self.cloud().context("the functions were not started")?.invoke("migrate", &json!({})).await.context("the update that was repeated")?;
        self.the_new_release_takes_over().await
    }

    async fn the_new_release_takes_over(&mut self) -> Result<()> {
        sqlx::raw_sql("DROP FUNCTION IF EXISTS public.at_a_step CASCADE; DROP FUNCTION IF EXISTS public.at_the_clocks CASCADE").execute(&self.pool).await?;
        self.quiet().await?;
        self.cloud().context("the functions were not started")?.of_before(&[]);
        self.older = false;
        Ok(())
    }

    async fn newest_step(&self) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations").fetch_one(&self.pool).await?)
    }

    async fn at_a_step(&self, when: &str, then: &str) -> Result<()> {
        let sql = format!(
            "CREATE FUNCTION public.at_a_step() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN {then}; RETURN NEW; END $$;
             CREATE TRIGGER at_a_step {when} EXECUTE FUNCTION public.at_a_step();"
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&self.pool).await.context("standing in the way of an update")?;
        Ok(())
    }

    /// How the newest payment asked of a member since then stands in the database, or nothing when there is none.
    pub async fn newest_payment_is(&self, n: usize, from: DateTime<Utc>) -> Result<Option<String>> {
        let state: Option<(String,)> = sqlx::query_as(
            "SELECT state::text FROM billing.payment WHERE account_id = $1::uuid AND created_at >= $2 ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(self.account(n))
        .bind(from)
        .fetch_optional(&self.pool)
        .await?;
        Ok(state.map(|s| s.0))
    }
}
