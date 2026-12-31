//! The last day of a membership moves after a person decided about some of its days.

use anyhow::{Context, Result, ensure};
use chrono::{Days, NaiveDate};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::bank::State;
use crate::random::Dice;
use crate::unbilled::{Decides, Unbilled};
use crate::world::{FINANCE, Member, PRICE, World, list, string};

/// What a month of the extra costs.
pub const EXTRA: i64 = 2_000;
/// The member of a seeded club who is billed in time, and nobody decides anything about them.
const IN_TIME: usize = 3;

impl World {
    /// Staff change something about a membership, with the terms set aside.
    pub async fn changes(&self, n: usize, mut change: Value) -> Result<()> {
        let sql = "SELECT id::text, version FROM memberships.membership WHERE account_id = $1::uuid";
        let (id, version): (String, i32) = sqlx::query_as(sql).bind(self.account(n)).fetch_one(&self.pool).await?;
        change["reason"] = "They asked for it".into();
        change["waive"] = true.into();
        self.post_version(FINANCE, "POST", &format!("/v1/memberships/{id}/changes"), version.into(), change).await?.done().map(drop)
    }

    /// Staff set another price for a member from a day on.
    pub async fn costs_from(&self, n: usize, price: i64, on: &str) -> Result<()> {
        self.changes(n, json!({ "kind": "price", "price_minor": price, "price_reason": "staff_override", "until": null, "on": on })).await
    }

    /// A person confirms what a run asks about a payer, and Harbor goes on with them.
    pub async fn says_the_amount_is_right(&self, run: &str, n: usize, amount: i64) -> Result<()> {
        let page = self.get(&format!("/v1/billing/runs/{run}/items?limit=200")).await?;
        let item = list(&page["items"]).iter().find(|i| i["account_id"] == self.account(n)).with_context(|| format!("the run does not know Ada{n}"))?;
        let path = format!("/v1/billing/runs/{run}/items/{}/confirm", string(item, "/id"));
        self.at_the_desk(&path, json!({ "total_minor": amount })).await?.done()?;
        // Harbor bills them in the background.
        for _ in 0..600 {
            if self.billed_in_all(self.account(n)).await? > 0 && self.waits_for(n).await?.is_empty() {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        anyhow::bail!("a person said yes, and Ada{n} was not billed within a minute")
    }

    /// Moves the last day of a member, or lets them stay.
    pub async fn last_day(&self, n: usize, day: Option<NaiveDate>) -> Result<()> {
        let sql = "SELECT ends_on FROM memberships.membership WHERE account_id = $1::uuid";
        let now: Option<NaiveDate> = sqlx::query_scalar(sql).bind(self.account(n)).fetch_one(&self.pool).await?;
        match (now, day) {
            (now, day) if now == day => Ok(()),
            (Some(now), Some(day)) if day > now => self.changes(n, json!({ "kind": "extend", "ends_on": day })).await,
            (_, Some(day)) => self.changes(n, json!({ "kind": "cancel", "last_day": day })).await,
            (_, None) => self.changes(n, json!({ "kind": "extend", "ends_on": null })).await,
        }
    }

    /// What is on the list for a member, the oldest month first.
    pub async fn waits_for(&self, n: usize) -> Result<Vec<Unbilled>> {
        Ok(self.not_billed().await?.into_iter().filter(|u| u.whose == n).collect())
    }

    /// There is one month on the list, it is of this member, and it comes to this much.
    pub async fn only_this_waits(&self, n: usize, month: &str, amount: i64) -> Result<Unbilled> {
        let all = self.not_billed().await?;
        let [one] = all.as_slice() else { anyhow::bail!("{month} of Ada{n} is open with {amount}, and the list says {all:?}") };
        ensure!((one.whose, one.month.as_str(), one.amount) == (n, month, amount), "{month} of Ada{n} is open with {amount}, and the list says {one:?}");
        Ok(one.clone())
    }

    /// A person bills it by hand, and staff charge the card for what is open then.
    pub async fn is_billed_and_paid(&self, about: &Unbilled) -> Result<()> {
        self.decides(FINANCE, Decides::ToBill, about).await?.done()?;
        self.pays_what_is_open(about.whose).await
    }

    /// Staff charge the card of a payer for each bill that is open.
    pub async fn pays_what_is_open(&self, n: usize) -> Result<()> {
        let sql = "SELECT id::text, open_minor FROM billing.invoice_standing WHERE account_id = $1::uuid AND open_minor > 0 ORDER BY due_on, id";
        let open: Vec<(String, i64)> = sqlx::query_as(sql).bind(self.account(n)).fetch_all(&self.pool).await?;
        for (bill, amount) in open {
            self.charge(n, amount, Some(&bill)).await?.done()?;
        }
        Ok(())
    }

    /// Nobody is billed for it, and the club gives it up.
    pub async fn is_given_up(&mut self, about: &Unbilled) -> Result<()> {
        self.decides(FINANCE, Decides::ToLetItGo, about).await?.done()?;
        self.is_let_go(about);
        Ok(())
    }

    /// What the provider took from a member so far.
    pub async fn took(&self, n: usize) -> Result<i64> {
        let shopper = self.shopper(n);
        Ok(self.book().await?.charges.iter().filter(|c| c.shopper == shopper && c.state == State::Taken).map(|c| c.amount).sum())
    }

    /// All bills a payer ever got, less every credit note.
    pub async fn billed_in_all(&self, account: &str) -> Result<i64> {
        let sql = "SELECT coalesce(sum(CASE kind WHEN 'credit_note' THEN -total_minor ELSE total_minor END), 0)::bigint FROM billing.invoice WHERE account_id = $1::uuid";
        Ok(sqlx::query_scalar(sql).bind(account).fetch_one(&self.pool).await?)
    }

    pub async fn credit_of(&self, n: usize) -> Result<i64> {
        let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
        Ok(crate::world::number(&account, "/credit_minor"))
    }

    /// Nothing is open or left over, and the provider took exactly this much.
    pub async fn has_paid_exactly(&self, n: usize, amount: i64) -> Result<()> {
        let (took, billed, credit) = (self.took(n).await?, self.billed_in_all(self.account(n)).await?, self.credit_of(n).await?);
        ensure!(
            (took, billed, credit) == (amount, amount, 0),
            "payer {n} owes {amount} in all. {took} was taken, {billed} was billed, and {credit} of credit is left over"
        );
        Ok(())
    }

    /// A member takes an extra from today on that is paid by the month. Gives what its days in this month cost.
    pub async fn takes_an_extra(&mut self, n: usize) -> Result<i64> {
        let extra = json!({ "kind": "add_addon", "name": "Locker", "price_minor": EXTRA, "cadence": "monthly", "until": null, "while_frozen": false });
        let before: i64 = self.waits_for(n).await?.iter().map(|u| u.amount).sum();
        self.changes(n, extra).await?;
        let after: i64 = self.waits_for(n).await?.iter().map(|u| u.amount).sum();
        let (first, today) = (self.first_of_month()?, self.today()?);
        let all = (first + chrono::Months::new(1) - first).num_days();
        let exact = EXTRA * (all - (today - first).num_days());
        let part = after - before;
        ensure!((part * all - exact).abs() < all, "the extra costs {EXTRA} a month, and its days from {today} on come to {part}");
        self.told[n].monthly += EXTRA;
        self.told[n].owed_besides -= EXTRA - part;
        Ok(part)
    }

    /// The member is gone before April begins, and this much of March was given back to them.
    pub fn is_gone_after(&mut self, n: usize, given_back: i64) {
        self.told[n].owed_besides -= self.told[n].monthly;
        self.told[n].forgiven += given_back;
    }

    /// For the cents that a month in parts can come to beside a whole one.
    pub fn owes_more(&mut self, n: usize, cents: i64) {
        self.told[n].owed_besides += cents;
    }

    pub fn is_a_company(&self, n: usize) -> bool {
        self.told[n].pays_for.is_some()
    }

    fn first_of_month(&self) -> Result<NaiveDate> {
        Ok(self.today()?.format("%Y-%m-01").to_string().parse()?)
    }

    /// The club adds a tax to every price, and the members have to pay it from now on. Gives what a month comes to with it.
    pub async fn adds_a_tax(&mut self, millionths: i64) -> Result<i64> {
        let path = format!("/v1/clubs/{}/billing", self.club);
        self.at_the_desk(&path, json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await?.done()?;
        let rate = json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": millionths, "starts_on": "2031-01-01" } });
        self.at_the_desk(&path, rate).await?.done()?;
        let (plan,): (Uuid,) = sqlx::query_as("SELECT plan_id FROM memberships.membership LIMIT 1").fetch_one(&self.pool).await?;
        let of_the_plan = json!({ "plan": { "plan_id": plan, "ledger_code": "income", "tax_category": "sales" } });
        self.at_the_desk(&path, of_the_plan).await?.done()?;
        let whole = PRICE + (PRICE * millionths + 500_000) / 1_000_000;
        for t in &mut self.told {
            t.monthly = whole;
        }
        Ok(whole)
    }
}

/// Three members were left out in March, one of them with an extra. Until April comes, last days move, runs come, and a person
/// bills or lets go what is listed, in any order. Then everybody stays after all.
///
/// Whatever was done on the way, what each was billed and what was given up have to come to the whole price then. That needs no
/// knowledge of how Harbor counts the days of a month.
pub async fn lives(seed: u64) -> Result<()> {
    let mut dice = Dice::new(seed);
    eprintln!("PROOF_SEED={seed}");
    let mut w = World::open(vec![Member::card(); IN_TIME + 1]).await?;
    w.leaves_out(&[0, 1, 2]).await?;
    w.takes_an_extra(2).await?;
    while w.today()? < "2031-03-20".parse()? {
        let (n, today) = (dice.below(IN_TIME as u64) as usize, w.today()?);
        match dice.below(10) {
            0..=3 => {
                let day = (dice.below(5) > 0).then(|| today + Days::new(2 + dice.below(8)));
                eprintln!("{today}: the last day of Ada{n} is {day:?}");
                w.last_day(n, day).await?;
            }
            4 | 5 => {
                eprintln!("{today}: a run");
                w.bill().await?;
            }
            6 => {
                // Somebody decides while a run works on the same days. Whoever comes second is told so.
                let Some(about) = w.waits_for(n).await?.first().cloned() else { continue };
                let what = if dice.below(2) == 0 { Decides::ToLetItGo } else { Decides::ToBill };
                eprintln!("{today}: a run, and at the same moment {what:?} {about:?}");
                let run = w.preview().await?;
                let (began, said) = tokio::join!(w.act(&run, json!({ "action": "start" })), w.decides(FINANCE, what, &about));
                began?;
                let went = said?.went()?;
                w.is_taken_up_again(&run).await?;
                w.finished(&run).await?;
                if went && what == Decides::ToLetItGo {
                    w.is_let_go(&about);
                }
                w.pays_what_is_open(n).await?;
            }
            what => {
                let Some(about) = w.waits_for(n).await?.first().cloned() else { continue };
                eprintln!("{today}: {} {about:?}", if what == 7 { "let go" } else { "billed by hand" });
                if what == 7 { w.is_given_up(&about).await? } else { w.is_billed_and_paid(&about).await? }
            }
        }
        w.nobody_leaves_tomorrow().await?;
        w.days(1).await?;
    }
    for n in 0..IN_TIME {
        w.last_day(n, None).await?;
    }
    while w.today()? < "2031-04-02".parse()? {
        w.days(1).await?;
    }
    w.bill().await?;
    w.rest().await?;
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the list has {:?}", w.not_billed().await?);
    for n in 0..=IN_TIME {
        let t = &w.told[n];
        w.has_paid_exactly(n, 2 * t.monthly + t.owed_besides - t.forgiven).await?;
    }
    w.proven().await
}

impl World {
    /// Whoever is gone would have to buy a new membership, so everybody whose last day is near stays a while.
    async fn nobody_leaves_tomorrow(&self) -> Result<()> {
        let soon = self.today()? + Days::new(1);
        for n in 0..IN_TIME {
            let sql = "SELECT ends_on FROM memberships.membership WHERE account_id = $1::uuid";
            let last: Option<NaiveDate> = sqlx::query_scalar(sql).bind(self.account(n)).fetch_one(&self.pool).await?;
            if last.is_some_and(|l| l <= soon) {
                self.last_day(n, Some(soon + Days::new(4))).await?;
            }
        }
        Ok(())
    }
}
