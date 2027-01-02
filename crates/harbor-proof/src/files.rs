//! Files that come in over the page Harbor has for them, as staff do it: they send them, look at what a load
//! would do, say yes to what waits, and load. Harbor charges the club all the while.
//!
//! The truth is worked out here, from what the files say when they are read to their end. Harbor is never asked.

use std::time::Duration;

use anyhow::{Result, bail, ensure};
use chrono::{Months, NaiveDate};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};

use crate::bank::{Back, State};
use crate::relay::Cut;
use crate::world::{FINANCE, Member, PRICE, World, causes, list, shopper, string};

/// A membership the files have and Harbor has not. One of the club's payers pays for it, with the card they have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Newcomer {
    pub name: &'static str,
    pub payer: usize,
    pub price: &'static str,
    pub starts: &'static str,
    /// The last billed day.
    pub through: &'static str,
    /// Frozen for all of March.
    pub frozen: bool,
    /// Free for all of March.
    pub free: bool,
}

impl Newcomer {
    pub const fn of(payer: usize, name: &'static str) -> Self {
        Self { name, payer, price: "129.00", starts: "2030-08-01", through: "2031-02-28", frozen: false, free: false }
    }

    fn number(&self) -> String {
        format!("M-{}", self.name)
    }
}

/// Bea is frozen in March and Cal has March for free, and only later files of the export say so. Dee is neither.
pub const CHILDREN: [Newcomer; 3] =
    [Newcomer { frozen: true, ..Newcomer::of(0, "Bea") }, Newcomer { free: true, ..Newcomer::of(1, "Cal") }, Newcomer::of(2, "Dee")];

/// What each of the three payers owes for March and for any later month, with the children.
pub const MARCH: [i64; 3] = [PRICE, PRICE, 2 * PRICE];
const LATER: i64 = 2 * PRICE;

/// The file of an export in front of which a load stands still.
#[derive(Clone, Copy, Debug)]
pub enum Before {
    Memberships,
    /// Who pays a part of them.
    Parts,
    Freezes,
    PriceChanges,
}

impl Before {
    fn table(self) -> &'static str {
        match self {
            Self::Memberships => "memberships.membership",
            Self::Parts => "billing.split",
            Self::Freezes => "memberships.membership_freeze",
            Self::PriceChanges => "memberships.brought_price",
        }
    }
}

/// As long as this is there, everybody can read those rows and nobody writes them.
pub struct Standing(Transaction<'static, Postgres>);

impl Standing {
    pub async fn goes_on(self) -> Result<()> {
        Ok(self.0.rollback().await?)
    }
}

pub fn money(minor: i64) -> String {
    format!("{}.{:02}", minor / 100, minor % 100)
}

impl World {
    /// A club of three payers with a card each. Harbor charges it, and nobody paid for March yet.
    pub async fn with_three_payers() -> Result<Self> {
        Self::open(vec![Member::card(); 3]).await
    }

    /// Everything Harbor has from the old system already, and these besides.
    pub fn export(&self, new: &[Newcomer]) -> Vec<(&'static str, String)> {
        let mut files = self.own_files();
        let mut freezes = String::from("id,membership_id,starts_on,ends_on,reason\n");
        let mut prices = String::from("id,membership_id,starts_on,ends_on,amount,currency,reason\n");
        for n in new {
            let (number, name) = (n.number(), n.name);
            for (file, text) in &mut files {
                *text += &match *file {
                    "people.csv" => format!("P-{name},{name},Moss,1980-02-03\n"),
                    "memberships.csv" => format!("{number},L1,C1,P{},active,{},{},{},USD\n", n.payer, n.starts, n.through, n.price),
                    "membership_people.csv" => format!("MP-{name},{number},P-{name}\n"),
                    _ => String::new(),
                };
            }
            if n.frozen {
                freezes += &format!("F-{name},{number},2031-03-01,2031-03-31,Away\n");
            }
            if n.free {
                prices += &format!("C-{name},{number},2031-03-01,2031-03-31,0.00,USD,One month free\n");
            }
        }
        files.extend([("freezes.csv", freezes), ("price_changes.csv", prices)]);
        files
    }

    /// The children's files again, with one thing about Dee's membership as somebody wrote it over there since.
    pub fn export_with_another_dee(&self, row: &str) -> Result<Vec<(&'static str, String)>> {
        const DEE: &str = "M-Dee,L1,C1,P2,active,2030-08-01,2031-02-28,129.00,USD\n";
        let mut files = self.export(&CHILDREN);
        for (file, text) in &mut files {
            if *file == "memberships.csv" {
                ensure!(text.contains(DEE), "Dee is not in the files as this story knows her");
                *text = text.replace(DEE, &format!("M-Dee,{row}\n"));
            } else if *file == "plans.csv" {
                *text += "L2,All Clubs,monthly\nL3,One Club for a year,yearly\n";
            }
        }
        Ok(files)
    }

    /// One of the two at the desk sends files and has them checked. Gives where the import is.
    pub async fn sends_files(&self, who: usize, files: Vec<(&'static str, String)>) -> Result<String> {
        let named: Vec<Value> = files.iter().map(|(name, text)| json!({ "name": name, "size": text.len() })).collect();
        let import = self.post_as(who, "/v1/imports", json!({ "files": named })).await?.done()?;
        for (name, text) in files {
            let to = list(&import["files"]).iter().find(|f| f["name"] == name).map(|f| string(f, "/url")).unwrap_or_default();
            // A server takes the file itself, and on AWS a bucket does.
            let put = if to.starts_with("http") {
                self.http.put(&to)
            } else {
                self.ask(0, "PUT", &to)?.header("cookie", self.signed_in(who - FINANCE).await?).header("x-harbor-request", "1")
            };
            let said = put.body(text).send().await?;
            ensure!(said.status().is_success(), "{name} was sent to {to:?} and answered {}", said.status());
        }
        let path = format!("/v1/imports/{}", string(&import, "/id"));
        self.post_as(who, &format!("{path}/check"), json!({})).await?.done()?;
        self.import_becomes(&path, &["ready"]).await?;
        Ok(path)
    }

    /// Waits until an import is in one of these states.
    pub async fn import_becomes(&self, path: &str, states: &[&str]) -> Result<Value> {
        let mut now = Value::Null;
        for _ in 0..900 {
            now = self.get(path).await?;
            if states.contains(&string(&now, "/state").as_str()) {
                return Ok(now);
            }
            ensure!(now["state"] != "failed", "the import failed: {now}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("the import did not become {states:?}: {now}")
    }

    /// The memberships that wait for a person, as the check of an import lists them. One can stand beside several files,
    /// and it is asked about once.
    pub async fn waits_in(&self, path: &str) -> Result<Vec<Value>> {
        self.waits_at(path, "preview").await
    }

    /// The same as the import says it, in `preview` after a check or in `counts` after a load.
    pub async fn waits_at(&self, path: &str, at: &str) -> Result<Vec<Value>> {
        // A key reads the same question without any name.
        let import = self.send(FINANCE, "GET", path, &[], None).await?.done()?;
        let mut all: Vec<Value> = Vec::new();
        let files = list(&import[at]);
        let first = files.iter().filter(|c| c["file"] == "memberships").chain(files.iter().filter(|c| c["file"] != "memberships"));
        for waits in first.flat_map(|c| list(&c["waiting"])) {
            if all.iter().all(|a| a["number"] != waits["number"]) {
                all.push(waits.clone());
            }
        }
        Ok(all)
    }

    /// Somebody who has just signed in says that Harbor charges for everything that waits.
    pub async fn says_yes(&self, who: usize, path: &str) -> Result<()> {
        ensure!(!self.waits_in(path).await?.is_empty(), "nothing waits in this import, so nobody was asked");
        self.answers(who, path, false).await
    }

    /// The same, or that each one is what Harbor has under another number.
    pub async fn answers(&self, who: usize, path: &str, same: bool) -> Result<()> {
        let waits = self.waits_in(path).await?;
        let choices: Vec<Value> = waits.iter().map(|w| json!({ "number": w["number"], "other": w["other"], "same": same })).collect();
        if choices.is_empty() {
            return Ok(());
        }
        self.post_as(who, &format!("{path}/arrivals"), json!({ "choices": choices })).await?.done()?;
        self.import_becomes(path, &["ready"]).await?;
        let left = self.waits_in(path).await?;
        ensure!(left.is_empty(), "somebody answered for everything, and these still wait: {left:?}");
        Ok(())
    }

    /// Presses Load. Gives whether Harbor took it.
    pub async fn presses_load(&self, who: usize, path: &str) -> Result<bool> {
        self.presses_load_and(who, path, json!({})).await
    }

    /// The same, and the file wins over what was changed in Harbor since.
    pub async fn presses_load_over(&self, who: usize, path: &str) -> Result<bool> {
        self.presses_load_and(who, path, json!({ "overwrite": true, "currencies_right": true })).await
    }

    /// The same, and somebody says that another currency than the one of the club is right.
    pub async fn presses_load_with_its_currencies(&self, who: usize, path: &str) -> Result<bool> {
        self.presses_load_and(who, path, json!({ "currencies_right": true })).await
    }

    async fn presses_load_and(&self, who: usize, path: &str, choice: Value) -> Result<bool> {
        let said = self.send(who, "POST", &format!("{path}/load"), &[World::fresh_key()], Some(choice)).await?;
        if !said.went()? {
            eprintln!("the load was refused: {}", said.body["detail"]);
            return Ok(false);
        }
        Ok(true)
    }

    /// Waits until a load is over. One that says to try again is tried again, as staff would.
    pub async fn is_loaded(&self, who: usize, path: &str) -> Result<()> {
        for _ in 0..3 {
            let now = self.import_becomes(path, &["done", "failed", "ready"]).await?;
            if now["state"] == "done" {
                return Ok(());
            }
            eprintln!("the load is {} and is pressed again: {}", now["state"], now["failure"]);
            self.presses_load(who, path).await?;
        }
        self.import_becomes(path, &["done"]).await.map(drop)
    }

    /// Whether the check of an import asks a person about this membership as the file has it now.
    pub async fn asks_about(&self, path: &str, new: &Newcomer) -> Result<bool> {
        let minor = new.price.replace('.', "").parse::<i64>()?;
        let shown =
            |w: &Value| w["number"] == new.number() && w["amount_minor"] == minor && w["starts_on"] == new.starts && string(w, "/person").contains(new.name);
        Ok(self.waits_in(path).await?.iter().any(shown))
    }

    /// Each membership of an export is in Harbor once.
    pub async fn nothing_came_twice(&self, memberships: i64) -> Result<()> {
        let (there,): (i64,) = sqlx::query_as("SELECT count(*) FROM memberships.membership").fetch_one(&self.pool).await?;
        ensure!(there == memberships, "LOADED TWICE: the files have {memberships} memberships, and Harbor has {there}");
        Ok(())
    }

    /// The children of the club are sent, and somebody agrees to their price. Gives the import, which waits for its load.
    pub async fn children_are_agreed_to(&self) -> Result<String> {
        let path = self.sends_files(FINANCE, self.export(&CHILDREN)).await?;
        let waits = self.waits_in(&path).await?;
        ensure!(waits.len() == CHILDREN.len(), "three children are new, and these wait for a person: {waits:?}");
        self.says_yes(FINANCE, &path).await?;
        Ok(path)
    }

    pub async fn stands_before(&self, file: Before) -> Result<Standing> {
        let mut held = self.pool.begin().await?;
        sqlx::query(sqlx::AssertSqlSafe(format!("LOCK TABLE {} IN SHARE MODE", file.table()))).execute(&mut *held).await?;
        Ok(Standing(held))
    }

    /// The connections that wait to write those rows, after some time if nobody does before.
    pub async fn who_stands(&self, file: Before, within: Duration) -> Result<Vec<i32>> {
        let began = std::time::Instant::now();
        loop {
            let waiting: Vec<(i32,)> = sqlx::query_as(
                "SELECT DISTINCT pid FROM pg_locks WHERE NOT granted AND relation = to_regclass($1) AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            )
            .bind(file.table())
            .fetch_all(&self.pool)
            .await?;
            if !waiting.is_empty() || began.elapsed() >= within {
                return Ok(waiting.into_iter().map(|w| w.0).collect());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Loads until just before this file of the export, and there the power goes, or on AWS the function is stopped
    /// at its time limit. A server is started again, and there the database has no room for what comes next, so
    /// the load stops for good until somebody presses again. On AWS nobody gets the message for now.
    pub async fn is_stopped_in_a_load(&mut self, path: &str, file: Before) -> Result<()> {
        let mut standing = self.stands_before(file).await?;
        if let Some(cloud) = self.cloud() {
            cloud.quiet().await?;
            cloud.stop_before_saving(0, true);
            cloud.stop("worker", Duration::from_secs(20));
        }
        ensure!(self.presses_load(FINANCE, path).await?, "the load did not begin");
        let there = self.who_stands(file, Duration::from_secs(60)).await?;
        ensure!(!there.is_empty(), "the load never came to {file:?}, so it was not stopped there");
        if let Some(cloud) = self.cloud() {
            let mut on = 0;
            while !cloud.keeps_one_away() {
                on += 1;
                ensure!(on < 600, "the function that loads was not stopped at its time limit");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            // The database notices that it is gone.
            self.hang_up(&there).await?;
            standing.goes_on().await?;
        } else {
            self.power_cut().await?;
            self.hang_up(&there).await?;
            let no_room = format!(
                "CREATE FUNCTION public.no_room() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'this story has no room for it' USING ERRCODE = '53100'; END $$;
                 CREATE TRIGGER no_room BEFORE INSERT ON {} FOR EACH ROW EXECUTE FUNCTION public.no_room()",
                file.table()
            );
            sqlx::raw_sql(sqlx::AssertSqlSafe(no_room)).execute(&mut *standing.0).await?;
            standing.0.commit().await?;
            causes("this story has no room for it", 1)?;
            self.start().await?;
            self.import_becomes(path, &["failed"]).await?;
        }
        let now = self.get(path).await?;
        ensure!(now["state"] != "done", "the load is over, so there is no half of it: {now}");
        Ok(())
    }

    /// What stopped the load is over, and it goes on to its end.
    pub async fn goes_on_loading(&self, path: &str) -> Result<()> {
        match self.cloud() {
            Some(cloud) => cloud.hand_on(),
            None => {
                sqlx::raw_sql("DROP FUNCTION public.no_room CASCADE").execute(&self.pool).await?;
            }
        }
        self.is_loaded(FINANCE, path).await?;
        self.quiet().await
    }

    /// Loads while the power goes at one of the statements, and starts Harbor again. Gives whether the power went before the load was over.
    pub async fn loads_through_a_power_cut(&mut self, path: &str, cut: Cut) -> Result<bool> {
        self.signed_in(0).await?;
        self.relay.cut(Some(cut));
        let press = async {
            // The answer may be lost with everything else.
            let _ = self.presses_load(FINANCE, path).await;
            self.import_becomes(path, &["done"]).await.map(drop)
        };
        let off = tokio::select! {
            off = self.relay.went_off(Duration::from_secs(90)) => off,
            done = press => {
                done?;
                false
            }
        };
        self.power_cut().await?;
        self.start().await?;
        self.is_loaded(FINANCE, path).await?;
        Ok(off)
    }

    /// How many statements it takes to load this import.
    pub async fn statements_to_load(&self, path: &str) -> Result<u64> {
        let before = self.relay.statements();
        ensure!(self.presses_load(FINANCE, path).await?, "the load did not begin");
        self.import_becomes(path, &["done"]).await?;
        Ok(self.relay.statements() - before)
    }

    /// Bills the month of today. Gives false when Harbor says that it cannot now, for which it needs a reason about the files or the month.
    pub async fn bills_unless_told_to_wait(&mut self) -> Result<bool> {
        match self.bill().await {
            Err(e) if format!("{e:#}").contains("was answered 409") => {
                eprintln!("no run now: {e:#}");
                Ok(false)
            }
            run => run.map(|_| true),
        }
    }

    /// What the provider took from this payer in all, less what it gave back.
    pub async fn paid_in_all(&self, n: usize) -> Result<i64> {
        let book = self.book().await?;
        let theirs = |psp: &str| book.charges.iter().any(|c| c.psp == psp && c.shopper == shopper(n));
        let taken: i64 = book.charges.iter().filter(|c| c.shopper == shopper(n) && c.state == State::Taken).map(|c| c.amount).sum();
        let back: i64 = book.refunds.iter().filter(|r| r.state == Back::Given && theirs(&r.payment)).map(|r| r.amount).sum();
        Ok(taken - back)
    }

    /// Nobody paid more than their files say they owe by now. `why` says what Harbor would have had to know.
    pub async fn nobody_paid_too_much(&self, owe: [i64; 3], why: &str) -> Result<()> {
        let mut wrong = Vec::new();
        for (n, owes) in owe.into_iter().enumerate() {
            let paid = self.paid_in_all(n).await?;
            if paid > owes {
                wrong.push(format!("Ada{n} paid {} and owes {}", money(paid), money(owes)));
            }
        }
        ensure!(wrong.is_empty(), "PAID TOO MUCH: {}. {why}", wrong.join(", "));
        Ok(())
    }

    /// Both months are billed, and everybody paid what the files say when they are read to their end.
    pub async fn children_are_billed_once(mut self) -> Result<()> {
        self.bills_unless_told_to_wait().await?;
        self.everybody_paid(MARCH).await?;
        let april = self.today()?.format("%Y-%m-02").to_string().parse::<NaiveDate>()? + Months::new(1);
        self.until(&april.to_string(), true).await?;
        self.bills_unless_told_to_wait().await?;
        self.everybody_paid(MARCH.map(|m| m + LATER)).await?;
        for (t, march) in self.told.iter_mut().zip(MARCH) {
            // Every month of theirs is alike but the first.
            (t.monthly, t.owed_besides) = (LATER, t.owed_besides + march - LATER);
        }
        self.proven().await
    }

    /// A person starts a second run today, and it has another bill of this payer.
    pub fn two_runs_take_a_bill_each_today(&mut self, n: usize) -> Result<()> {
        let today = (self.shopper(n), self.clock.now()?.date_naive());
        self.two_runs.push(today);
        Ok(())
    }

    /// The story knows of something that this payer owes besides the months.
    pub fn owes_besides(&mut self, n: usize, amount: i64) {
        self.told[n].owed_besides += amount;
    }

    pub async fn everybody_paid(&self, owe: [i64; 3]) -> Result<()> {
        self.nobody_paid_too_much(owe, "The files were loaded to their end.").await?;
        for (n, owes) in owe.into_iter().enumerate() {
            let paid = self.paid_in_all(n).await?;
            ensure!(paid == owes, "LEFT OUT: Ada{n} paid {} and owes {}, and nobody refused anything", money(paid), money(owes));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_everybody_owes_follows_from_the_files() {
        for (n, march) in MARCH.into_iter().enumerate() {
            let theirs = CHILDREN.iter().filter(|c| c.payer == n);
            let costs: i64 = theirs.clone().filter(|c| !c.frozen && !c.free).count() as i64 * PRICE;
            assert_eq!(march, PRICE + costs);
            assert_eq!(LATER, PRICE + theirs.count() as i64 * PRICE);
        }
    }

    #[test]
    fn amounts_are_written_as_people_read_them() {
        assert_eq!([money(12_900), money(5), money(129_000)], ["129.00", "0.05", "1290.00"]);
    }
}
