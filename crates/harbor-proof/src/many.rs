//! One thing done to many members at once, and the work that Harbor does once a night.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::person::{Person, Press};
use crate::unbilled::{Decides, Unbilled};
use crate::world::{FINANCE, Reply, World, number, string};

/// What is asked for these members of one month.
fn asks(club: &str, what: Decides, these: &[Unbilled]) -> Result<(String, Value)> {
    let first = these.first().context("nobody was chosen")?;
    ensure!(these.iter().all(|u| u.month == first.month && !u.fee), "one press is about the days of one month: {these:?}");
    let ids: Vec<&str> = these.iter().map(|u| u.membership.as_str()).collect();
    let amounts: serde_json::Map<String, Value> = these.iter().map(|u| (u.membership.clone(), u.amount.into())).collect();
    let mut set = json!({ "club_id": club, "month": first.month, "amounts": amounts });
    let name = match what {
        Decides::ToBill => "unbilled.bill",
        Decides::ToLetItGo => {
            set["reason"] = "Agreed with the manager".into();
            "unbilled.let-go"
        }
    };
    Ok((format!("/v1/bulk/{name}"), json!({ "select": { "ids": ids }, "set": set })))
}

/// What the look before the press said.
#[derive(Debug)]
pub struct Look {
    pub count: i64,
    pub can: i64,
    /// Why some are left out, and how many for each reason.
    pub cannot: Vec<(String, i64)>,
    pub mark: Option<String>,
}

fn seen(said: Reply) -> Result<Look> {
    let said = said.done()?;
    let cannot = crate::world::list(&said["cannot"]).iter().map(|c| (string(c, "/key"), number(c, "/count"))).collect();
    Ok(Look { count: number(&said, "/count"), can: number(&said, "/can"), cannot, mark: said["mark"].as_str().map(str::to_owned) })
}

impl World {
    /// One of the two at the desk looks at what it would come to. Nothing changes.
    pub async fn looks_at_many(&self, who: usize, what: Decides, these: &[Unbilled]) -> Result<Look> {
        let (path, mut body) = asks(&self.club, what, these)?;
        body["dry_run"] = true.into();
        seen(self.send(who, "POST", &path, &[Self::fresh_key()], Some(body)).await?)
    }

    /// They do what they have looked at.
    pub async fn decides_for_many(&self, who: usize, what: Decides, these: &[Unbilled], look: &Look) -> Result<Reply> {
        let (path, mut body) = asks(&self.club, what, these)?;
        body["mark"] = look.mark.clone().context("nothing can be done for any of them")?.into();
        self.send(who, "POST", &path, &[Self::fresh_key()], Some(body)).await
    }

    /// The work of such a press comes to its end. Gives how many were done and how many were not.
    pub async fn many_are_done(&self, who: usize, said: &Reply) -> Result<(i64, i64)> {
        ensure!(said.status == 202, "{} was answered {}: {}", said.to, said.status, said.body);
        self.job_ends(who, &string(&said.body, "/job_id")).await
    }

    async fn job_ends(&self, who: usize, job: &str) -> Result<(i64, i64)> {
        let mut last = Value::Null;
        for _ in 0..300 {
            last = self.send(who, "GET", &format!("/v1/jobs/{job}"), &[], None).await?.done()?;
            if last["state"] == "done" {
                self.quiet().await?;
                return Ok((number(&last, "/done"), number(&last, "/failed")));
            }
            ensure!(last["state"] != "failed", "the work for many stopped: {last}");
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        bail!("the work for many did not come to its end: {last}")
    }

    /// Somebody pressed for many, and the power went before they had an answer. The regular work goes on with it.
    pub async fn the_newest_work_goes_on(&self) -> Result<(i64, i64)> {
        let job: String = sqlx::query_scalar("SELECT id::text FROM platform.long_job ORDER BY created_at DESC LIMIT 1").fetch_one(&self.pool).await?;
        // It is taken up once nobody has worked on it for five minutes.
        self.an_hour_goes_by().await?;
        self.job_ends(FINANCE, &job).await
    }

    /// A key may neither look at many nor do anything to them.
    pub async fn a_key_may_not_decide_for_many(&self, these: &[Unbilled]) -> Result<()> {
        for what in [Decides::ToBill, Decides::ToLetItGo] {
            let look = self.looks_at_many(FINANCE, what, these).await?;
            let (path, body) = asks(&self.club, what, these)?;
            for more in [json!({ "dry_run": true }), json!({ "mark": look.mark })] {
                let mut body = body.clone();
                for (k, v) in more.as_object().into_iter().flatten() {
                    body[k] = v.clone();
                }
                let said = self.send(0, "POST", &path, &[Self::fresh_key()], Some(body)).await?;
                ensure!(said.status == 403, "a key was not refused: {} was answered {}: {}", said.to, said.status, said.body);
            }
        }
        Ok(())
    }

    /// How much one person may let go in a day without the permission for more.
    pub async fn limits_what_is_let_go(&self, most: i64) -> Result<()> {
        let now = self.get(&format!("/v1/clubs/{}/billing", self.club)).await?;
        self.limit_refunds(number(&now, "/settings/version"), most).await
    }

    /// A colleague decides about one month of one member.
    pub async fn a_colleague_decides(&self, who: &Person, what: Decides, about: &Unbilled) -> Result<Reply> {
        let (path, body) = what.asks(about);
        self.press(who, &Press::new(path, body)).await
    }

    /// The same look by a colleague.
    pub async fn a_colleague_looks_at_many(&self, who: &Person, what: Decides, these: &[Unbilled]) -> Result<Look> {
        let (path, mut body) = asks(&self.club, what, these)?;
        body["dry_run"] = true.into();
        seen(self.press(who, &Press::new(path, body)).await?)
    }

    /// Time passes until three at night at the club, and the work of that hour is done.
    pub async fn until_three_at_night(&self) -> Result<()> {
        let sql = "SELECT (extract(hour FROM x) * 60 + extract(minute FROM x))::bigint FROM (SELECT now() AT TIME ZONE 'America/New_York' AS x) y";
        let now: i64 = sqlx::query_scalar(sql).fetch_one(&self.pool).await?;
        self.minutes((27 * 60 + 5 - now).rem_euclid(24 * 60))?;
        self.database_follows().await?;
        self.nightly().await?;
        self.deliver().await.map(drop)
    }

    /// What is open and undecided is gone from the table, as a fault somewhere else could leave it.
    pub async fn the_list_loses_everything(&self) -> Result<u64> {
        Ok(sqlx::query("DELETE FROM billing.missed_days WHERE settled_at IS NULL").execute(&self.pool).await?.rows_affected())
    }
}
