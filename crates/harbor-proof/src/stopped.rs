//! Holds Harbor up at a moment that is over too soon to be met by luck, from the database's side.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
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
    /// Why a payment failed.
    Cause,
    /// What a person decided about a month that nobody was billed for.
    Decision,
}

impl Saving {
    fn table(self) -> &'static str {
        match self {
            Saving::Bill => "billing.invoice",
            Saving::Charge => "billing.payment",
            Saving::Paid => "billing.settlement",
            Saving::Cause => "billing.payment_failure",
            Saving::Decision => "billing.missed_days",
        }
    }
}

/// More often than Harbor ever tries by itself.
const TIRED: i32 = 10;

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
            Saving::Cause => "LOCK TABLE billing.payment_failure IN SHARE MODE",
            Saving::Decision => "LOCK TABLE billing.missed_days IN SHARE MODE",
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
    pub async fn hang_up(&self, on: &[i32]) -> Result<usize> {
        let sql = "SELECT count(*) FILTER (WHERE pg_terminate_backend(pid)) FROM unnest($1::int[]) pid";
        let (gone,): (i64,) = sqlx::query_as(sql).bind(on).fetch_one(&self.pool).await?;
        ensure!(gone > 0, "no connection was ended, so this story shows nothing");
        Ok(usize::try_from(gone)?)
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

    /// From now on the database refuses to save this for one member, and saves it for everybody else.
    pub async fn refuses(&self, what: Saving, n: usize) -> Result<()> {
        self.refuses_these(what, &[n]).await
    }

    /// The same for more than one of them.
    pub async fn refuses_these(&self, what: Saving, who: &[usize]) -> Result<()> {
        self.instead_of_saving(what, who, "RAISE EXCEPTION 'this story refuses it'").await
    }

    /// The same for the first try only. What a sequence has counted stays when everything else is undone.
    pub async fn refuses_once(&self, what: Saving, n: usize) -> Result<()> {
        sqlx::raw_sql("CREATE SEQUENCE public.tries_to_save; GRANT USAGE ON SEQUENCE public.tries_to_save TO PUBLIC").execute(&self.pool).await?;
        self.instead_of_saving(what, &[n], "IF nextval('public.tries_to_save') = 1 THEN RAISE EXCEPTION 'this story refuses it once'; END IF").await
    }

    /// The same without a word: nothing is saved, and nobody is told why.
    pub async fn vanishes(&self, what: Saving, n: usize) -> Result<()> {
        self.instead_of_saving(what, &[n], "RETURN NULL").await
    }

    async fn instead_of_saving(&self, what: Saving, who: &[usize], does: &str) -> Result<()> {
        let whose = if matches!(what, Saving::Paid) { "(SELECT account_id FROM billing.invoice WHERE id = NEW.invoice_id)" } else { "NEW.account_id" };
        let sql = format!(
            "CREATE FUNCTION public.refuses() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
               IF {whose} = ANY('{{{}}}'::uuid[]) THEN {does}; END IF; RETURN NEW; END $$;
             CREATE TRIGGER refuses BEFORE INSERT ON {} FOR EACH ROW EXECUTE FUNCTION public.refuses()",
            who.iter().map(|n| self.account(*n)).collect::<Vec<_>>().join(","),
            what.table()
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&self.pool).await.context("making the database refuse something")?;
        Ok(())
    }

    pub async fn refuses_nothing(&self) -> Result<()> {
        sqlx::raw_sql("DROP FUNCTION public.refuses CASCADE").execute(&self.pool).await?;
        Ok(())
    }

    /// Harbor tries a run again by itself until it says that it comes no further and waits for somebody.
    pub async fn gives_up(&mut self, run: &str) -> Result<Value> {
        self.gives_up_on(run, 1).await
    }

    /// The same where so many payers are in the way.
    pub async fn gives_up_on(&mut self, run: &str, many: i64) -> Result<Value> {
        for tries in 1..=TIRED {
            if self.tried(run, tries, many).await? {
                return self.get(&format!("/v1/billing/runs/{run}")).await;
            }
            // The regular work goes on with it. A server does that once a minute, and at once when it starts.
            if self.cloud().is_some() {
                self.regular_work().await?;
            } else {
                self.power_cut().await?;
                self.start().await?;
            }
        }
        bail!("Harbor tried {TIRED} times, and nobody was ever told that this run comes no further")
    }

    /// Waits until this try is over for everybody. Gives whether the run waits for somebody now.
    async fn tried(&self, run: &str, tries: i32, many: i64) -> Result<bool> {
        for _ in 0..600 {
            let (tried, waiting, state): (i32, i64, String) = sqlx::query_as(
                "SELECT max(i.tries), count(*) FILTER (WHERE i.state IN ('new', 'invoiced', 'charging')), r.state
                 FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id WHERE r.id = $1::uuid GROUP BY r.state",
            )
            .bind(run)
            .fetch_one(&self.pool)
            .await?;
            if state == "paused" {
                return Ok(true);
            }
            if tried >= tries && waiting == many {
                // What became of the try is written down right after it.
                tokio::time::sleep(Duration::from_secs(1)).await;
                return Ok(self.get(&format!("/v1/billing/runs/{run}")).await?["state"] == "paused");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("nobody made try number {tries} in a minute: {}", self.get(&format!("/v1/billing/runs/{run}")).await?)
    }

    /// The months in which a run left somebody out who is not billed since, with how many they are.
    pub async fn left_out(&self) -> Result<Vec<(String, i64)>> {
        let billing = self.get(&format!("/v1/billing?club_id={}", self.club)).await?;
        Ok(list(&billing["left_out"]).iter().map(|l| (string(l, "/month"), l["payers"].as_i64().unwrap_or(0))).collect())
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
