//! Files that say who pays a part of a membership, at a club that Harbor charges.
//!
//! What everybody owes is worked out here, from the files that somebody agreed to.

use anyhow::{Context, Result, ensure};
use chrono::{Days, Months, NaiveDate};
use serde_json::{Value, json};

use crate::files::{CHILDREN, MARCH, money};
use crate::plain::{self, part};
use crate::world::{FINANCE, MANAGER, PRICE, Reply, World};

/// What the first member pays of what the third has, in every file here.
const BESIDE: i64 = 1_000;

#[derive(Clone, Copy, Debug)]
pub enum Pays {
    Amount(i64),
    Percent(i64),
}

/// The membership of the second member, as a file has it, and who pays a part of it.
#[derive(Clone, Copy, Debug)]
pub struct Bill {
    pub price: i64,
    /// Nobody pays a part without it.
    pub pays: Option<Pays>,
    pub by: usize,
    /// Nobody else pays a part after March.
    pub only_in_march: bool,
}

/// The first member pays 50.00 a month of it.
pub const AGREED: Bill = Bill { price: PRICE, pays: Some(Pays::Amount(5_000)), by: 0, only_in_march: false };

impl Bill {
    /// What each of the three owes for March, or for a later month.
    pub fn owes(&self, march: bool) -> [i64; 3] {
        let mut all = [PRICE + BESIDE, self.price, PRICE - BESIDE];
        let theirs = match self.pays {
            Some(_) if self.only_in_march && !march => 0,
            Some(Pays::Amount(minor)) => minor,
            Some(Pays::Percent(percent)) => self.price * percent / 100,
            None => 0,
        };
        all[1] -= theirs;
        all[self.by] += theirs;
        all
    }

    fn rows(&self) -> String {
        let mut rows = format!("id,membership_id,person_id,pays,amount,currency,percent,ends_on\nB1,M2,P0,amount,{},USD,,\nB2,M2,P2,rest,,,,\n", money(BESIDE));
        let ends = if self.only_in_march { "2031-03-31" } else { "" };
        let pays = match self.pays {
            Some(Pays::Amount(minor)) => format!("amount,{},USD,", money(minor)),
            Some(Pays::Percent(percent)) => format!("percent,,,{percent}"),
            None => return rows,
        };
        rows += &format!("S1,M1,P{},{pays},{ends}\nS2,M1,P1,rest,,,,\n", self.by);
        rows
    }
}

impl World {
    /// The files of the club with this bill in them.
    pub fn files_with(&self, bill: &Bill) -> Result<Vec<(&'static str, String)>> {
        const PRICED: &str = ",2031-02-28,129.00,USD\n";
        let mut files = self.own_files();
        for (_, text) in files.iter_mut().filter(|(name, _)| *name == "memberships.csv") {
            let at = text.find("\nM1,").and_then(|row| text[row..].find(PRICED).map(|price| row + price));
            let Some(at) = at else { anyhow::bail!("the files have no second member: {text}") };
            text.replace_range(at..at + PRICED.len(), &format!(",2031-02-28,{},USD\n", money(bill.price)));
        }
        files.push(("membership_payers.csv", bill.rows()));
        Ok(files)
    }

    /// The files of the club, in which one place says something else.
    pub fn own_files_with(&self, was: &str, is: &str) -> Result<Vec<(&'static str, String)>> {
        let mut files = self.own_files();
        let Some((_, text)) = files.iter_mut().find(|(name, _)| *name == "memberships.csv") else { anyhow::bail!("there is no file of memberships") };
        ensure!(text.matches(was).count() == 1, "{was:?} is not once in the files: {text}");
        *text = text.replace(was, is);
        if let Some((_, plans)) = files.iter_mut().find(|(name, _)| *name == "plans.csv") {
            for plan in ["L2,All Clubs,monthly\n", "L3,One Club for a year,yearly\n"] {
                if !plans.contains(plan) {
                    plans.push_str(plan);
                }
            }
        }
        Ok(files)
    }

    /// Three payers, a bill that two of them share, and somebody who agreed to it. Nobody paid for March yet.
    pub async fn with_a_shared_bill() -> Result<Self> {
        let w = Self::with_three_payers().await?;
        w.harbor_charges_everybody().await?;
        w.agrees_to(w.files_with(&AGREED)?).await?;
        Ok(w)
    }

    /// What files change waits for a person only where Harbor charges.
    pub async fn harbor_charges_everybody(&self) -> Result<()> {
        let sql = "SELECT bool_and(platform.billed_by_harbor(c.id, p.id)) FROM platform.club c, people.person p";
        let (here,): (Option<bool>,) = sqlx::query_as(sql).fetch_one(&self.pool).await?;
        ensure!(here == Some(true), "Harbor does not charge this club, so this story shows nothing");
        Ok(())
    }

    /// Somebody sends files, sees what they change, says yes to all of it and loads them.
    pub async fn agrees_to(&self, files: Vec<(&'static str, String)>) -> Result<Vec<Value>> {
        let path = self.sends_files(FINANCE, files).await?;
        let asked = self.waits_in(&path).await?;
        self.says_yes(FINANCE, &path).await?;
        ensure!(self.presses_load(FINANCE, &path).await?, "the load did not begin");
        self.is_loaded(FINANCE, &path).await?;
        Ok(asked)
    }

    /// Somebody else sends files and loads them without an answer. Gives what waits.
    pub async fn loads_without_a_yes(&self, files: Vec<(&'static str, String)>, over: bool) -> Result<Vec<Value>> {
        let path = self.sends_files(MANAGER, files).await?;
        let asked = self.waits_in(&path).await?;
        let began = if over { self.presses_load_over(MANAGER, &path).await? } else { self.presses_load(MANAGER, &path).await? };
        if began {
            self.is_loaded(MANAGER, &path).await?;
        }
        Ok(asked)
    }

    /// The files name the last day that anybody billed, Harbor too. Harbor takes no row that names an earlier one.
    async fn knowing_harbors_bills(&self, mut files: Vec<(&'static str, String)>) -> Result<Vec<(&'static str, String)>> {
        let sql =
            "SELECT r.source_key, greatest(m.billed_through, (SELECT max(last_day) FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL))
             FROM platform.import_record r JOIN memberships.membership m ON m.id = r.target_id WHERE r.file = 'memberships'";
        let all: Vec<(String, Option<NaiveDate>)> = sqlx::query_as(sql).fetch_all(&self.pool).await?;
        for (_, text) in files.iter_mut().filter(|(name, _)| *name == "memberships.csv") {
            let at = text.lines().next().and_then(|head| head.split(',').position(|c| c == "billed_through")).context("the files have no last billed day")?;
            let row = |line: &str| {
                let mut values: Vec<String> = line.split(',').map(ToString::to_string).collect();
                let harbor = all.iter().find(|(number, _)| *number == values[0]).and_then(|(_, day)| *day);
                if let Some(day) = harbor.filter(|day| values[at].parse::<NaiveDate>().is_ok_and(|there| there < *day)) {
                    values[at] = day.to_string();
                }
                values.join(",") + "\n"
            };
            *text = text.lines().map(row).collect();
        }
        Ok(files)
    }

    /// Somebody lets the files win over what Harbor wrote since. Gives the import, and what it asks a person once it is loaded.
    pub async fn files_win(&self, files: Vec<(&'static str, String)>) -> Result<(String, Vec<Value>)> {
        self.files_win_as_they_are(self.knowing_harbors_bills(files).await?).await
    }

    /// The same with files that know nothing of what Harbor billed.
    pub async fn files_win_as_they_are(&self, files: Vec<(&'static str, String)>) -> Result<(String, Vec<Value>)> {
        let path = self.sends_files(FINANCE, files).await?;
        ensure!(self.presses_load_over(FINANCE, &path).await?, "the load did not begin");
        self.is_loaded(FINANCE, &path).await?;
        let asked = self.waits_at(&path, "counts").await?;
        Ok((path, asked))
    }

    /// Every night until this day Harbor shows the price of the file as the one that the import brought.
    pub async fn shows_every_night_until(&mut self, day: &str, n: usize, price: i64) -> Result<()> {
        let day: NaiveDate = day.parse()?;
        let id = self.membership_of(n).await?;
        loop {
            let page = self.get(&format!("/v1/memberships/{id}")).await?.to_string();
            let says = format!("{} USD, as the last import brought it", money(price));
            ensure!(page.contains(&says), "THE PRICE OF THE FILE IS LOST on {}: nothing says {says:?}: {page}", self.today()?);
            if self.today()? >= day {
                return Ok(());
            }
            self.days(1).await?;
        }
    }

    /// Somebody says yes to all that such an import asked.
    pub async fn says_yes_to(&self, path: &str, asked: &[Value]) -> Result<Reply> {
        ensure!(!asked.is_empty(), "NOBODY IS ASKED: the files won over what Harbor has, and nothing waits");
        let choices: Vec<Value> = asked.iter().map(|w| json!({ "number": w["number"], "other": w["other"], "same": false })).collect();
        let said = self.post_as(FINANCE, &format!("{path}/arrivals"), json!({ "choices": choices })).await?;
        if said.status < 300 {
            self.import_becomes(path, &["ready", "done"]).await?;
        }
        Ok(said)
    }

    /// Both of it, and the same files are loaded that way once more. Gives what was asked.
    pub async fn agrees_after_a_bill(&self, files: Vec<(&'static str, String)>) -> Result<Vec<Value>> {
        let (path, asked) = self.files_win(files.clone()).await?;
        self.says_yes_to(&path, &asked).await?.done()?;
        let (_, left) = self.files_win(files).await?;
        ensure!(left.is_empty(), "ASKED AGAIN about what somebody has answered: {left:?}");
        Ok(asked)
    }

    /// March and April are billed, and everybody paid exactly this for them.
    pub async fn both_months_are_billed(mut self, march: [i64; 3], april: [i64; 3]) -> Result<()> {
        self.bills_unless_told_to_wait().await?;
        self.everybody_paid(march).await?;
        self.april_is_billed(march, april).await
    }

    /// The same once March was billed.
    pub async fn april_is_billed(self, march: [i64; 3], april: [i64; 3]) -> Result<()> {
        self.months_are_billed(march, &[april]).await
    }

    /// The months after this one are billed one by one, and everybody paid exactly this for each of them. `before` is what they have paid by now.
    pub async fn months_are_billed(mut self, before: [i64; 3], months: &[[i64; 3]]) -> Result<()> {
        let mut paid = before;
        for month in months {
            let second = self.today()?.format("%Y-%m-02").to_string().parse::<NaiveDate>()? + Months::new(1);
            // Over a whole year a night a week is enough, and every month still begins after one.
            while months.len() > 6 && self.today()? + Days::new(7) < second {
                self.minutes(6 * 24 * 60)?;
                self.days(1).await?;
            }
            self.until(&second.to_string(), true).await?;
            self.bills_unless_told_to_wait().await?;
            paid = [0, 1, 2].map(|n| paid[n] + month[n]);
            self.everybody_paid(paid).await?;
        }
        let Some(last) = months.last() else { return Ok(()) };
        // Every month counts as the last one, and what the others differ from it stands beside them.
        let billed = plain::months(1, "2031-03-01".parse()?, self.today()?);
        for (n, t) in self.told.iter_mut().enumerate() {
            (t.monthly, t.owed_besides) = (last[n], t.owed_besides + paid[n] - billed * last[n]);
        }
        self.proven().await
    }

    /// The children's files. Bea is frozen until this day, or the files no longer have her freeze. Dee is away in June in all of them.
    pub fn files_with_a_freeze(&self, until: Option<&str>) -> Vec<(&'static str, String)> {
        let mut files = self.export(&CHILDREN);
        for (_, text) in files.iter_mut().filter(|(name, _)| *name == "freezes.csv") {
            let bea = until.map(|day| format!("F-Bea,M-Bea,2031-03-01,{day},Away\n")).unwrap_or_default();
            *text = format!("id,membership_id,starts_on,ends_on,reason\n{bea}F-Dee,M-Dee,2031-06-01,2031-06-30,Away\n");
        }
        files
    }

    /// The children are in, as somebody agreed to, and Bea is frozen for March.
    pub async fn with_a_freeze() -> Result<Self> {
        let w = Self::with_three_payers().await?;
        w.harbor_charges_everybody().await?;
        w.agrees_to(w.files_with_a_freeze(Some("2031-03-31"))).await?;
        Ok(w)
    }
}

/// What the three owe for March when Bea is frozen only until the fifteenth.
pub fn half_a_freeze() -> [i64; 3] {
    [MARCH[0] + PRICE - part(PRICE, 15, 31), MARCH[1], MARCH[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_paid_by_one_and_not_by_the_other() {
        let all = AGREED.owes(true);
        assert_eq!(all, [18_900, 7_900, 11_900]);
        assert_eq!(Bill { pays: Some(Pays::Percent(25)), by: 2, ..AGREED }.owes(true), [13_900, 9_675, 15_125]);
        assert_eq!(Bill { only_in_march: true, ..AGREED }.owes(false), Bill { pays: None, ..AGREED }.owes(true));
    }
}
