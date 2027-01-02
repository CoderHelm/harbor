//! One thing done to many members at once, and the work that Harbor does once a night.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::carried::InTheWay;
use crate::person::{Person, Press};
use crate::unbilled::{Decides, Unbilled};
use crate::world::{FINANCE, Member, PRICE, Reply, World, number, string};

/// So many at once that Harbor does not do them all before it answers, but a hundred at a time afterwards.
pub const MANY: usize = 130;
/// How many of them are done in one go.
pub const ONE_PART: i64 = 100;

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
    /// Nobody made a run in March or April. The one in May bills two months to everybody, and March of all of them is left.
    pub async fn with_march_of_many_open() -> Result<(Self, Vec<Unbilled>)> {
        let mut w = Self::open(vec![Member::card(); MANY]).await?;
        while w.today()? < "2031-05-01".parse()? {
            w.days(1).await?;
        }
        w.bill().await?;
        let all = w.not_billed().await?;
        ensure!(
            all.len() == MANY && all.iter().all(|u| u.month == "2031-03-01" && u.amount == PRICE),
            "March of {MANY} members is open, and the list has {} entries, such as {:?}",
            all.len(),
            all.first()
        );
        w.each_has_bills_for(2).await?;
        Ok((w, all))
    }

    /// Every member has bills for so many months, by all the bills there are.
    pub async fn each_has_bills_for(&self, months: i64) -> Result<()> {
        let sql = "SELECT a.id::text, coalesce(sum(CASE i.kind WHEN 'credit_note' THEN -i.total_minor ELSE i.total_minor END), 0)::bigint
             FROM billing.account a LEFT JOIN billing.invoice i ON i.account_id = a.id GROUP BY a.id";
        let all: Vec<(String, i64)> = sqlx::query_as(sql).fetch_all(&self.pool).await?;
        let of = |n: usize| all.iter().find(|(account, _)| account == self.account(n)).map_or(0, |(_, billed)| *billed);
        let (mut less, mut more) = (Vec::new(), Vec::new());
        for n in 0..self.members.len() {
            match of(n) - months * PRICE {
                0 => {}
                x if x > 0 => more.push((n, x)),
                x => less.push((n, x)),
            }
        }
        ensure!(more.is_empty(), "BILLED TWICE: {} members have bills for more than {months} months: {more:?}", more.len());
        ensure!(less.is_empty(), "MISSED: {} members have bills for less than {months} months: {less:?}", less.len());
        Ok(())
    }

    /// March of all of them was billed by a person, and nobody was charged for it. Some pay, and the others owe it where staff see it.
    pub async fn march_of_many_was_billed_once(mut self, all: &[Unbilled]) -> Result<()> {
        self.each_has_bills_for(3).await?;
        ensure!(self.not_billed().await?.is_empty(), "March is billed, and the list still has {} entries", self.not_billed().await?.len());
        for of in [&all[0], &all[MANY - 1]] {
            ensure!(self.took(of.whose).await? == 2 * PRICE, "billing a missed month charges nobody, and {} was taken", self.took(of.whose).await?);
            // One card is charged once a day.
            self.days(1).await?;
            self.pays_what_is_open(of.whose).await?;
        }
        self.until_three_at_night().await?;
        ensure!(self.not_billed().await?.is_empty(), "everybody is billed, and the night listed {} entries", self.not_billed().await?.len());
        self.each_has_bills_for(3).await?;
        self.rest().await?;
        self.proven().await
    }

    /// Whoever comes to this membership waits.
    pub async fn stands_at(&self, about: &Unbilled) -> Result<InTheWay> {
        let mut tx = self.pool.begin().await?;
        let held = sqlx::query("SELECT 1 FROM memberships.membership WHERE id = $1::uuid FOR UPDATE").bind(&about.membership).execute(&mut *tx).await?;
        ensure!(held.rows_affected() == 1, "there is no such membership: {about:?}");
        Ok(InTheWay::new(tx))
    }

    /// How many of them the work that an answer names has done so far.
    pub async fn many_done_so_far(&self, said: &Reply) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT done FROM platform.long_job WHERE id = $1::uuid").bind(string(&said.body, "/job_id")).fetch_one(&self.pool).await?)
    }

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
        for _ in 0..900 {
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
        // On AWS a clock of its own looks every five minutes for what was left.
        if self.cloud().is_some() {
            self.pages_are_asked_about().await?;
        }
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
