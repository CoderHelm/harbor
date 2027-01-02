//! A club that Harbor bills every month without anybody starting it. Here the clock goes past the hour, and nobody presses.

use std::ffi::OsString;
use std::io::{ErrorKind, Write};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};

use crate::bank::State;
use crate::plain;
use crate::restored::Beside;
use crate::stopped::Saving;
use crate::world::{FINANCE, Member, PRICE, Reply, World, causes, list, number, string};

pub const APRIL: &str = "2031-04-01";
pub const MAY: &str = "2031-05-01";
/// Six in the morning of the first at the club, in summer time.
const APRIL_AT_SIX: &str = "2031-04-01T10:00:00Z";

/// A server looks once a minute. Something else is wrong when it finds nothing for this long.
const LOOKS: Duration = Duration::from_secs(240);

/// More often than Harbor ever tries by itself.
const MOST_TRIES: i32 = 10;

/// What Harbor logs when its list of open invoices was not what the invoices say.
pub const LISTS: &str = "the lists kept something else about this invoice";

/// The copy of the database.
const COPY: &str = "proof_copy";
/// The copy of a server's files.
const OLD_FILES: &str = "files-of-the-copy";

impl World {
    fn by_itself_path(&self) -> String {
        format!("/v1/clubs/{}/billing/by-itself", self.club)
    }

    pub async fn about_by_itself(&self) -> Result<Value> {
        self.get(&self.by_itself_path()).await
    }

    /// Somebody bills March, and says that Harbor does it by itself from now on.
    pub async fn that_bills_by_itself(members: usize) -> Result<Self> {
        World::open(vec![Member::card(); members]).await?.bills_by_itself_from_now().await
    }

    pub async fn bills_by_itself_from_now(mut self) -> Result<Self> {
        let w = &mut self;
        // Whichever program of Harbor's comes to it first says what waits for a person. The story counts it all the same.
        (w.begins_by_itself, w.grumbles) = (true, &["harbor::billing::by_itself", "harbor::watch", "this story refuses it", LISTS]);
        w.bill().await?;
        let on = w.decides_by_itself(FINANCE, json!({ "bills": true })).await?.done()?;
        ensure!(on["month"] == APRIL && on["not_yet"].is_null(), "April is next, and Harbor says something else: {on}");
        let next: DateTime<Utc> = string(&on, "/next_at").parse()?;
        ensure!(next == APRIL_AT_SIX.parse::<DateTime<Utc>>()?, "it is to be billed at six in the morning of the first, and Harbor says {next}");
        Ok(self)
    }

    pub async fn decides_by_itself(&self, who: usize, what: Value) -> Result<Reply> {
        let version = number(&self.about_by_itself().await?, "/version");
        self.post_version(who, "PUT", &self.by_itself_path(), version, what).await
    }

    /// A key does not decide it, whatever it sends.
    pub async fn a_key_may_not_switch_it_on(&self) -> Result<()> {
        for what in [json!({ "bills": true }), json!({ "limit_percent": 1000 }), json!({ "bills": "perhaps" })] {
            let said = self.decides_by_itself(0, what.clone()).await?;
            ensure!(said.status == 403, "a key was not refused: {what} was answered {}: {}", said.status, said.body);
        }
        let said = self.send(0, "POST", &self.by_itself_path(), &[Self::fresh_key()], Some(json!({ "action": "go_on" }))).await?;
        ensure!(said.status == 403, "a key let billing go on: {} {}", said.status, said.body);
        ensure!(self.about_by_itself().await?["bills"].is_null(), "a key was refused, and something was decided");
        Ok(())
    }

    /// `harbor tidy` begins a month and leaves the work to a server, which looks once a minute. Waits until nothing of that is
    /// left, and fails when no server does it.
    pub(crate) async fn servers_work_it_off(&self) -> Result<()> {
        let begun = tokio::time::Instant::now();
        let mut first = None;
        loop {
            let left: Vec<(Value,)> = sqlx::query_as(
                "SELECT jsonb_build_object('run', r.id, 'month', r.period_start, 'by_itself', r.by_itself, 'state', r.state, 'told_at', r.told_at,
                   'created_at', r.created_at, 'updated_at', r.updated_at, 'now', now())
                 FROM billing.run r WHERE r.state = 'previewing' OR r.state = 'running' AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state IN ('new', 'invoiced', 'charging'))",
            )
            .fetch_all(&self.pool)
            .await?;
            if left.is_empty() {
                if let Some(first) = first {
                    // Straight to the log, since a story that passes shows nothing.
                    writeln!(
                        std::io::stderr(),
                        "NOTE after harbor tidy a server had this to do, and did it in {} seconds: {first:?}",
                        begun.elapsed().as_secs()
                    )?;
                }
                return Ok(());
            }
            ensure!(begun.elapsed() < LOOKS, "harbor tidy left this to a server, and none did it: {left:?}");
            first.get_or_insert(left);
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The days until the last of March go by as always. The hour of April is still to come.
    pub async fn until_the_last_of_march(&mut self) -> Result<()> {
        while self.today()? < "2031-03-31".parse::<NaiveDate>()? {
            self.days(1).await?;
        }
        for run in self.runs_by_itself(APRIL).await?.iter().filter(|r| r["state"] == "ready") {
            self.keeps_what_it_shows(&string(run, "/id")).await?;
        }
        Ok(())
    }

    /// Presses Start on a run as it is now, and gives the answer.
    pub async fn presses_start(&self, run: &str) -> Result<Reply> {
        let path = format!("/v1/billing/runs/{run}");
        let version = number(&self.get(&path).await?, "/version");
        self.post_version(FINANCE, "POST", &path, version, json!({ "action": "start" })).await
    }

    /// This much credit came to a member after the preview of a run, so their card is asked for that much less than it showed.
    pub fn got_credit_since(&mut self, run: &str, n: usize, amount: i64) {
        *self.credit_since.entry((run.to_owned(), self.account(n).to_owned())).or_default() += amount;
    }

    /// What was taken from a member last.
    pub async fn last_amount(&self, n: usize) -> Result<Option<i64>> {
        let shopper = self.shopper(n);
        Ok(self.book().await?.charges.iter().rfind(|c| c.shopper == shopper && c.state == State::Taken).map(|c| c.amount))
    }

    /// The clock goes on to so many minutes after the hour of April, and nothing else happens.
    pub async fn is_after_the_hour_by(&self, minutes: i64) -> Result<()> {
        self.is_after_the_hour_of(APRIL, minutes).await
    }

    /// The same for another month in which the club has summer time.
    pub async fn is_after_the_hour_of(&self, month: &str, minutes: i64) -> Result<()> {
        let hour: DateTime<Utc> = APRIL_AT_SIX.replace(APRIL, month).parse()?;
        let to_go = (hour - self.clock.now()?).num_seconds() + minutes * 60;
        ensure!(to_go > 0, "it is later than that already, so this story shows nothing");
        self.minutes((to_go + 59) / 60)?;
        self.database_follows().await
    }

    /// The runs of a month that Harbor began by itself, without the ones that were worked out again.
    pub async fn runs_by_itself(&self, month: &str) -> Result<Vec<Value>> {
        let all = self.get(&format!("/v1/billing/runs?club_id={}&kind=bill", self.club)).await?;
        let mine = |r: &&Value| r["by_itself"] == true && r["period_start"] == month && r["state"] != "dropped";
        Ok(list(&all).iter().filter(mine).cloned().collect())
    }

    /// Waits until Harbor by itself has a run that is like this. Nobody presses anything.
    async fn until_there_is(&self, what: &str, month: &str, like: impl Fn(&Value) -> bool) -> Result<Value> {
        let until = tokio::time::Instant::now() + LOOKS;
        loop {
            let runs = self.runs_by_itself(month).await?;
            if let Some(run) = runs.iter().find(|r| like(r)) {
                return Ok(run.clone());
            }
            if tokio::time::Instant::now() > until {
                bail!("nobody pressed, and there is no {what}: {runs:?}, {}", self.about_by_itself().await?);
            }
            if self.cloud().is_some() {
                self.regular_work().await?;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// The month as Harbor worked it out some days ahead. Gives what each account is to pay.
    pub async fn is_worked_out_ahead(&self) -> Result<Vec<(String, i64)>> {
        let run = self.until_there_is("month that was worked out", APRIL, |r| r["state"] == "ready").await?;
        self.amounts(&run).await
    }

    async fn amounts(&self, run: &Value) -> Result<Vec<(String, i64)>> {
        let page = self.get(&format!("/v1/billing/runs/{}/items?limit=200", string(run, "/id"))).await?;
        let mut all: Vec<_> = list(&page["items"]).iter().map(|i| (string(i, "/account_id"), number(i, "/total_minor"))).collect();
        all.sort();
        Ok(all)
    }

    /// Harbor bills this month by itself, to the end. Every charge is held against what the run says.
    pub async fn is_billed_by_itself(&mut self, month: &str) -> Result<Value> {
        let begun = |r: &Value| r["rest_of"].is_null() && matches!(string(r, "/state").as_str(), "running" | "done");
        let run = self.until_there_is("run that started", month, begun).await?;
        self.is_heard_out(&run).await
    }

    /// The small run for whoever was set aside.
    pub async fn is_billed_afterwards(&mut self, month: &str) -> Result<Value> {
        let begun = |r: &Value| r["rest_of"].is_string() && matches!(string(r, "/state").as_str(), "running" | "done");
        let run = self.until_there_is("small run for whoever was set aside", month, begun).await?;
        self.is_heard_out(&run).await
    }

    async fn is_heard_out(&mut self, run: &Value) -> Result<Value> {
        let id = string(run, "/id");
        self.keeps_what_it_shows(&id).await?;
        self.finished(&id).await?;
        let done = self.run_in(&id, &["done"]).await?;
        ensure!(done["started_by"] == "Harbor" && done["decided_by"].is_string(), "nobody can see who started this run and who decided it: {done}");
        Ok(done)
    }

    /// A person presses Start on this run as they saw it. Gives the status of the answer.
    pub async fn is_told_after_start(&self, run: &Value) -> Result<u16> {
        let path = format!("/v1/billing/runs/{}", string(run, "/id"));
        Ok(self.post_version(FINANCE, "POST", &path, number(run, "/version"), json!({ "action": "start" })).await?.status)
    }

    /// The run of a month ends, whoever started it.
    pub async fn is_billed_by_somebody(&mut self, month: &str) -> Result<()> {
        let run = self.until_there_is("run that started", month, |r| matches!(string(r, "/state").as_str(), "running" | "done")).await?;
        let id = string(&run, "/id");
        self.keeps_what_it_shows(&id).await?;
        self.finished(&id).await?;
        self.run_in(&id, &["done"]).await.map(drop)
    }

    /// Harbor bills this month by itself and comes no further at one payer. It tries again until it goes on without them.
    pub async fn is_billed_without_one(&mut self, month: &str) -> Result<Value> {
        let run = self.until_there_is("run that started", month, |r| matches!(string(r, "/state").as_str(), "running" | "done")).await?;
        let id = string(&run, "/id");
        for tries in 1..=MOST_TRIES {
            if self.is_tried(&id, tries).await? {
                return self.is_heard_out(&run).await;
            }
            // A server goes on with it once a minute, and at once when it starts.
            if self.cloud().is_some() { self.regular_work().await? } else { self.two_look_at_once().await? }
        }
        bail!("Harbor tried {MOST_TRIES} times and does not go on without one payer: {}", self.get(&format!("/v1/billing/runs/{id}")).await?)
    }

    /// Waits until this try is over for everybody. Gives whether the run is done.
    async fn is_tried(&self, run: &str, tries: i32) -> Result<bool> {
        for _ in 0..900 {
            let (tried, waiting, state): (i32, i64, String) = sqlx::query_as(
                "SELECT max(i.tries), count(*) FILTER (WHERE i.state IN ('new', 'invoiced', 'charging')), r.state
                 FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id WHERE r.id = $1::uuid GROUP BY r.state",
            )
            .bind(run)
            .fetch_one(&self.pool)
            .await?;
            if state == "done" {
                return Ok(true);
            }
            ensure!(state != "paused", "one payer stops the run for everybody: {}", self.get(&format!("/v1/billing/runs/{run}")).await?);
            if tried >= tries && waiting == 1 {
                // What became of the try is written down right after it.
                tokio::time::sleep(Duration::from_secs(1)).await;
                return Ok(self.get(&format!("/v1/billing/runs/{run}")).await?["state"] == "done");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("nobody made try number {tries}: {}", self.get(&format!("/v1/billing/runs/{run}")).await?)
    }

    pub async fn keeps_what_it_shows(&mut self, run: &str) -> Result<()> {
        let page = self.get(&format!("/v1/billing/runs/{run}/items?limit=200")).await?;
        for item in list(&page["items"]) {
            // What was shown before the start is what counts.
            self.previews.entry((run.to_owned(), string(item, "/id"))).or_insert_with(|| item.clone());
        }
        Ok(())
    }

    /// Somebody pauses the billing that starts by itself.
    pub async fn is_paused(&self) -> Result<()> {
        let now = self.at_the_desk(&self.by_itself_path(), json!({ "action": "pause" })).await?.done()?;
        ensure!(!now["paused_at"].is_null(), "it was paused, and Harbor says {now}");
        Ok(())
    }

    /// Somebody lets it go on again.
    pub async fn goes_on_by_itself(&self) -> Result<()> {
        let now = self.at_the_desk(&self.by_itself_path(), json!({ "action": "go_on" })).await?.done()?;
        ensure!(now["paused_at"].is_null(), "it was to go on, and Harbor says {now}");
        Ok(())
    }

    /// Nothing was started for April, however often Harbor looks.
    pub async fn nothing_starts(&self) -> Result<()> {
        for _ in 0..2 {
            self.regular_work().await?;
        }
        let begun: Vec<Value> =
            self.runs_by_itself(APRIL).await?.into_iter().filter(|r| !matches!(string(r, "/state").as_str(), "previewing" | "ready")).collect();
        ensure!(begun.is_empty(), "nothing was to start, and there is {begun:?}");
        Ok(())
    }

    /// Two of them look in the same moment: both servers as they start, or two functions.
    pub async fn two_look_at_once(&mut self) -> Result<()> {
        match self.cloud() {
            Some(cloud) => {
                let look = json!({ "job": "follow" });
                tokio::try_join!(cloud.invoke("worker", &look), cloud.invoke("worker", &look))?;
                Ok(())
            }
            None => {
                self.power_cut().await?;
                self.start().await
            }
        }
    }

    /// Everything stops while Harbor is about to save this in a month it bills by itself, and then it runs again.
    pub async fn stops_at_the_hour_while_saving(&mut self, what: Saving) -> Result<()> {
        let held = self.hold(what).await?;
        self.is_after_the_hour_by(1).await?;
        if self.cloud().is_some() {
            // The work that is held up never comes to rest.
            tokio::select! {
                looked = self.regular_work() => {
                    looked?;
                    self.who_waits(what).await?;
                }
                waits = self.who_waits(what) => { waits?; }
            }
        } else if self.who_waits(what).await.is_err() {
            // It looks once a minute, and may have done so right before.
            self.who_waits(what).await?;
        }
        self.power_cut().await?;
        held.let_go().await?;
        self.start().await?;
        // A charge is left alone for ten minutes, since its answer may be on its way.
        self.minutes(11)?;
        self.database_follows().await?;
        self.nightly().await
    }

    /// What stands beside the database about the months that began by themselves: each file, with its length and when it was written.
    fn written_beside(&self) -> Result<Vec<(OsString, u64, SystemTime)>> {
        let folder = match std::fs::read_dir(self.files.path().join("files/moves/by-itself")) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            folder => folder?,
        };
        let mut all = Vec::new();
        for file in folder {
            let file = file?;
            match file.metadata() {
                // It had another name by the time it was looked at.
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                about => {
                    let about = about?;
                    all.push((file.file_name(), about.len(), about.modified()?));
                }
            }
        }
        all.sort();
        Ok(all)
    }

    /// The power goes in the moment in which a server writes down beside the database that April began. Then it runs again.
    pub async fn stops_at_the_hour_while_writing_it_down(&mut self) -> Result<()> {
        let before = self.written_beside()?;
        self.is_after_the_hour_by(1).await?;
        let begun = tokio::time::Instant::now();
        while self.written_beside()? == before {
            ensure!(begun.elapsed() < LOOKS, "nothing was written down beside the database, so this story shows nothing");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        self.power_cut().await?;
        eprintln!("when the power went there was {:?}, and before that {before:?}", self.written_beside()?);
        self.start().await?;
        self.minutes(11)?;
        self.database_follows().await
    }

    /// A member pays another price from April on, for the plan or with an extra beside it.
    pub async fn pays_from_april(&mut self, n: usize, change: Value, monthly: i64) -> Result<()> {
        let sql = "SELECT id::text, version FROM memberships.membership WHERE account_id = $1::uuid";
        let (id, version): (String, i32) = sqlx::query_as(sql).bind(self.account(n)).fetch_one(&self.pool).await?;
        let mut body = change;
        body["on"] = APRIL.into();
        body["reason"] = "Agreed with the member".into();
        self.post_version(FINANCE, "POST", &format!("/v1/memberships/{id}/changes"), version.into(), body).await?.done()?;
        // March had the price from before.
        let (first, through) = ("2031-03-01".parse()?, self.billed.context("March is not billed")?);
        self.told[n].owed_besides += plain::months(self.told[n].monthly, first, through) - plain::months(monthly, first, through);
        self.told[n].monthly = monthly;
        // A function still hands this on when the answer is there, and the clock may not leap under it.
        self.quiet().await
    }

    /// What a run says about one member.
    pub async fn in_run(&self, run: &str, n: usize) -> Result<Value> {
        let page = self.get(&format!("/v1/billing/runs/{run}/items?limit=200")).await?;
        list(&page["items"]).iter().find(|i| i["account_id"] == self.account(n)).cloned().with_context(|| format!("Ada{n} is not in the run"))
    }

    /// Somebody says that the amount of a member is right.
    pub async fn says_it_is_right(&self, who: usize, run: &str, item: &Value) -> Result<Reply> {
        let path = format!("/v1/billing/runs/{run}/items/{}/confirm", string(item, "/id"));
        self.send(who, "POST", &path, &[Self::fresh_key()], Some(json!({ "total_minor": item["total_minor"] }))).await
    }

    async fn admin(&self) -> Result<(PgPool, String)> {
        let (server, name) = self.database.rsplit_once('/').context("the database has no name")?;
        Ok((PgPool::connect(&format!("{server}/postgres")).await?, name.to_owned()))
    }

    /// Harbor stops for a moment, its database is copied, and it goes on.
    pub async fn is_copied(&mut self) -> Result<()> {
        self.power_cut().await?;
        self.files_are_copied().await?;
        let (admin, name) = self.admin().await?;
        sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1").bind(&name).execute(&admin).await?;
        sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {COPY} TEMPLATE {name}"))).execute(&admin).await.context("copying the database")?;
        // Who may use a database is not part of what is copied.
        sqlx::query("UPDATE pg_database SET datacl = (SELECT datacl FROM pg_database WHERE datname = $1) WHERE datname = $2")
            .bind(&name)
            .bind(COPY)
            .execute(&admin)
            .await?;
        admin.close().await;
        self.start().await
    }

    async fn files_are_copied(&self) -> Result<()> {
        // A bucket is never put back to an earlier day.
        if self.cloud().is_some() { Ok(()) } else { self.takes_the_place("files", OLD_FILES).await }
    }

    async fn files_become(&mut self, files: Beside) -> Result<()> {
        match (files, self.cloud()) {
            (Beside::SinceThen, _) => Ok(()),
            (Beside::AsOld, None) => self.takes_the_place(OLD_FILES, "files").await,
            (Beside::AsOld, Some(_)) => bail!("only a server keeps its files on a disk"),
            (Beside::New, Some(cloud)) => {
                cloud.has_a_new_bucket();
                Ok(())
            }
            (Beside::New, None) => {
                self.installs = self.installs.map(|n| n + 1);
                self.is_gone("files").await
            }
        }
    }

    async fn is_gone(&self, folder: &str) -> Result<()> {
        match tokio::fs::remove_dir_all(self.files.path().join(folder)).await {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e).with_context(|| format!("removing {folder}")),
            _ => Ok(()),
        }
    }

    /// One folder beside the database is copied over another.
    async fn takes_the_place(&self, from: &str, to: &str) -> Result<()> {
        self.is_gone(to).await?;
        let (from, to) = (self.files.path().join(from), self.files.path().join(to));
        if !from.exists() {
            return Ok(());
        }
        let done = tokio::process::Command::new("cp").arg("-pR").args([&from, &to]).status().await?;
        ensure!(done.success(), "{} could not be copied", from.display());
        Ok(())
    }

    /// The copy takes the place of the database. Files and the provider know what happened since.
    pub async fn is_put_back(&mut self) -> Result<()> {
        self.is_put_back_beside(Beside::SinceThen).await
    }

    /// Whoever runs the server gives each install a name, as the documentation tells them how. On AWS each has one.
    pub async fn its_install_has_a_name(&mut self) -> Result<()> {
        self.installs = Some(0);
        self.power_cut().await?;
        self.start().await
    }

    /// The same beside these files. The provider knows what happened since in any case.
    pub async fn is_put_back_beside(&mut self, files: Beside) -> Result<()> {
        self.is_put_back_and_off(files).await?;
        self.start().await
    }

    /// The same, and Harbor is not started yet.
    pub async fn is_put_back_and_off(&mut self, files: Beside) -> Result<()> {
        self.power_cut().await?;
        let new = matches!(files, Beside::New);
        self.files_become(files).await?;
        let (admin, name) = self.admin().await?;
        sqlx::raw_sql(AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"))).execute(&admin).await?;
        sqlx::raw_sql(AssertSqlSafe(format!("ALTER DATABASE {COPY} RENAME TO {name}"))).execute(&admin).await.context("putting the copy back")?;
        admin.close().await;
        // It does not know who signed in since.
        *self.sessions.lock().await = Default::default();
        if new {
            // Copies of these seals lie only where Harbor ran before.
            let sql = "SELECT count(*) FROM platform.audit_seal WHERE stored_at IS NOT NULL AND broken_at IS NULL";
            let seals: i64 = sqlx::query_scalar(sql).fetch_one(&self.pool).await?;
            causes("the audit log no longer fits its seal", seals.try_into()?)?;
        }
        Ok(())
    }

    /// Harbor has begun a month by itself, and it goes on without anybody since one member could not be billed yet.
    pub async fn is_under_way(&self, month: &str) -> Result<String> {
        let run = string(&self.until_there_is("run that started", month, |r| r["state"] == "running").await?, "/id");
        self.is_tried(&run, 1).await?;
        self.run_in(&run, &["running"]).await?;
        Ok(run)
    }

    /// Nothing is in its way any more. It is tried once a minute, and nobody presses.
    pub async fn comes_to_its_end(&self, run: &str) -> Result<()> {
        for _ in 0..5 {
            self.regular_work().await?;
            if self.get(&format!("/v1/billing/runs/{run}")).await?["state"] == "done" {
                return Ok(());
            }
        }
        bail!("nothing is in the way of the run, and it does not end: {}", self.get(&format!("/v1/billing/runs/{run}")).await?)
    }

    /// The last invoice of a member disappears from the list of what is open, or stands there though it is paid.
    pub async fn the_list_goes_wrong(&self, n: usize) -> Result<()> {
        ensure!(self.wrong_in_the_list().await? == 0, "the list of open invoices was wrong before, so this story shows nothing");
        let last = "(SELECT id FROM billing.invoice WHERE account_id = $1::uuid AND kind = 'invoice' ORDER BY number DESC LIMIT 1)";
        let gone = format!("DELETE FROM billing.open_invoice WHERE id = {last}");
        if sqlx::query(AssertSqlSafe(gone)).bind(self.account(n)).execute(&self.pool).await?.rows_affected() == 0 {
            let more = format!(
                "INSERT INTO billing.open_invoice SELECT id, total_minor, club_id, account_id, currency, issued_on, due_on FROM billing.invoice WHERE id = {last}"
            );
            sqlx::query(AssertSqlSafe(more)).bind(self.account(n)).execute(&self.pool).await?;
        }
        ensure!(self.wrong_in_the_list().await? == 1, "the list of open invoices is not wrong, so this story shows nothing");
        Ok(())
    }

    /// How many invoices the list has otherwise than the bills and what was put against them, added up here.
    async fn wrong_in_the_list(&self) -> Result<i64> {
        let sql = "SELECT count(*) FROM (SELECT i.id, i.total_minor
               - (SELECT coalesce(sum(amount_minor), 0) FROM billing.settlement WHERE invoice_id = i.id)
               - (SELECT coalesce(sum(total_minor), 0) FROM billing.invoice WHERE credits_id = i.id) AS open
             FROM billing.invoice i WHERE i.kind = 'invoice') i LEFT JOIN billing.open_invoice o ON o.id = i.id WHERE i.open <> coalesce(o.open_minor, 0)";
        Ok(sqlx::query_scalar(sql).fetch_one(&self.pool).await?)
    }

    /// The work of the night comes by and puts the list right, and the run is in the same state before and after it.
    pub async fn the_night_mends_the_list_beside(&self, run: &str, state: &str) -> Result<()> {
        self.run_in(run, &[state]).await?;
        match self.cloud() {
            Some(cloud) => cloud.invoke("worker", &json!({ "source": "aws.events" })).await.map(drop)?,
            None => self.command(&["tidy"]).await.map(drop)?,
        }
        // A function can hand it on to another one.
        for _ in 0..300 {
            if self.wrong_in_the_list().await? == 0 {
                let now = self.get(&format!("/v1/billing/runs/{run}")).await?;
                ensure!(now["state"] == state, "the run is not {state} any more, so this story shows nothing: {now}");
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("the work of the night came by while a run was {state}, and the list of open invoices is still wrong")
    }

    /// Everybody has as many bills as they paid months, and Harbor began each month once.
    pub async fn each_month_once(&self, month: &str, members: usize, months: i64) -> Result<()> {
        let runs = self.runs_by_itself(month).await?;
        let whole = runs.iter().filter(|r| r["rest_of"].is_null()).count();
        ensure!(whole <= 1, "BILLED TWICE: {whole} runs began {month}: {runs:?}");
        for n in 0..members {
            let bills = self.bills_of(n).await?;
            ensure!(bills == months, "Ada{n} has {bills} bills for {months} months");
        }
        Ok(())
    }
}

/// So much more than the plan costs that somebody has to say it is right.
pub const FAR_TOO_MUCH: i64 = PRICE * 10;
/// A new extra that Harbor asks nobody about. Three of them make the month four times as dear.
pub const LARGE_EXTRA: i64 = PRICE * 4;

/// Some days go by, and whatever was charged stays charged once.
pub async fn stays_so(mut w: World, months: [i64; 3]) -> Result<()> {
    w.rest().await?;
    w.paid_months(months).await?;
    w.proven().await
}

/// Each amount alone looks right, and together they are four times last month. Gives the run that waits for a person.
pub async fn a_month_waits_for_a_person() -> Result<(World, String)> {
    causes("Harbor did not start this billing run", 1)?;
    let mut w = World::that_bills_by_itself(3).await?;
    for n in 0..3 {
        let locker = json!({ "kind": "add_addon", "name": "Locker", "price_minor": LARGE_EXTRA, "cadence": "monthly", "while_frozen": true });
        w.pays_from_april(n, locker, PRICE + LARGE_EXTRA).await?;
    }
    w.until_the_last_of_march().await?;
    w.is_after_the_hour_by(1).await?;
    w.nothing_starts().await?;
    w.paid_months([1; 3]).await?;
    let runs = w.runs_by_itself(APRIL).await?;
    let [run] = runs.as_slice() else { bail!("one run waits for a person, and there are {runs:?}") };
    let why = string(&w.get(&format!("/v1/billing/runs/{}", string(run, "/id"))).await?, "/stopped");
    ensure!(why.contains("more than last month"), "the run does not say why it waits: {why:?}");
    w.holds().await?;
    let run = string(run, "/id");
    Ok((w, run))
}

pub async fn a_person_starts_it(mut w: World, run: &str) -> Result<()> {
    w.keeps_what_it_shows(run).await?;
    w.act(run, json!({ "action": "start" })).await?;
    w.finished(run).await?;
    w.paid_months([6; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    stays_so(w, [6; 3]).await
}
