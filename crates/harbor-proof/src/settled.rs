//! The last day of a membership moves after a person decided about some of its days.

use anyhow::{Context, Result, ensure};
use chrono::{Days, NaiveDate};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::bank::State;
use crate::plain;
use crate::random::Dice;
use crate::unbilled::{Decides, Unbilled};
use crate::world::{FINANCE, MANAGER, Member, PRICE, World, list, string};

/// What a month of the extra costs.
pub const EXTRA: i64 = 2_000;
/// The member of a seeded club who is billed in time, and nobody decides anything about them.
const IN_TIME: usize = 3;
/// A month in parts can come to a few cents more or less than a whole one.
const CENTS: i64 = 4;

impl World {
    /// Staff change something about a membership, with the terms set aside.
    pub async fn changes(&self, n: usize, mut change: Value) -> Result<()> {
        let sql = "SELECT id::text, version FROM memberships.membership WHERE account_id = $1::uuid";
        let (id, version): (String, i32) = sqlx::query_as(sql).bind(self.account(n)).fetch_one(&self.pool).await?;
        change["reason"] = "They asked for it".into();
        change["waive"] = true.into();
        self.post_version(FINANCE, "POST", &format!("/v1/memberships/{id}/changes"), version.into(), change).await?.done()?;
        // The clock may be moved next, and nothing may still be at work with the time from before.
        self.quiet().await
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

    /// A club sells the plan of the members at the same price. One person writes the price, and another approves and publishes it.
    pub(crate) async fn is_for_sale_at(&self, club: &str, currency: &str) -> Result<()> {
        self.sells(self.plan_by_the_month().await?, club, currency).await
    }

    /// The plan has a price at this club.
    pub(crate) async fn sells(&self, plan: uuid::Uuid, club: &str, currency: &str) -> Result<()> {
        let values = json!({ "product": plan, "amount": { "amount_minor": PRICE, "currency": currency }, "clubs": [club] });
        let made = self.at_the_desk("/v1/content", json!({ "kind": "price", "values": values })).await?.done()?;
        let price = format!("/v1/content/{}", string(&made, "/id"));
        self.post_version(MANAGER, "POST", &format!("{price}/answer"), 1, json!({ "approved": true })).await?.done()?;
        self.post_version(MANAGER, "POST", &format!("{price}/publish"), 1, json!({})).await?.done()?;
        self.quiet().await
    }

    /// A member buys one more membership from today on, and says at once when its last day is.
    pub async fn buys_one_more_until(&self, n: usize, last: &str) -> Result<()> {
        let one = self.buys_one_more(n, None).await?;
        self.ends_the_one(&one, Some(last)).await
    }

    /// A member buys the plan once more from today on, with a fee on joining if there is one. The answer is the membership.
    pub async fn buys_one_more(&self, n: usize, fee: Option<i64>) -> Result<String> {
        self.is_for_sale_at(&self.club, "USD").await?;
        let plan: uuid::Uuid = sqlx::query_scalar("SELECT id FROM catalog.plan").fetch_one(&self.pool).await?;
        if let Some(fee) = fee {
            let fee = json!({ "amount_minor": fee, "currency": "USD" });
            sqlx::query("UPDATE catalog.plan SET joining_fee = $1").bind(fee).execute(&self.pool).await?;
        }
        let person = &self.told[n].person;
        let mut ask = json!({ "plan_id": plan, "club_id": self.club, "holder_id": person, "payer_id": person, "reason": "Walked in" });
        let quote = self.at_the_desk("/v1/memberships/preview", ask.clone()).await?.done()?;
        ensure!(quote["price_minor"] == PRICE, "it is sold for {PRICE}, and Harbor says {quote}");
        ask["shown"] = quote["plan_price"].clone();
        if let Some(fee) = fee {
            let said = &quote["joining_fee"];
            ensure!(said["amount_minor"] == fee && said["left_out"] == false, "joining costs {fee} once, and Harbor says {said}");
            ask["shown_joining_fee"] = fee.into();
        }
        let sold = self.at_the_desk("/v1/memberships", ask).await?.done()?;
        self.quiet().await?;
        Ok(string(&sold, "/id"))
    }

    /// Whoever buys from now on commits to a year.
    pub async fn sells_for_a_year_at_least(&self) -> Result<()> {
        sqlx::query("UPDATE catalog.plan SET commitment_months = 12").execute(&self.pool).await?;
        Ok(())
    }

    /// Somebody leaves before their commitment is over, and pays nothing for that.
    pub async fn leaves_early(&self, membership: &str, last: &str) -> Result<()> {
        let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1::uuid").bind(membership).fetch_one(&self.pool).await?;
        let change = json!({ "kind": "buy_out", "last_day": last, "fee_minor": 0, "reason": "They moved away", "waive": true });
        self.post_version(FINANCE, "POST", &format!("/v1/memberships/{membership}/changes"), version.into(), change).await?.done()?;
        self.quiet().await
    }

    /// The run itself names exactly this much of one membership as left out, and nothing else of this payer. Their card was asked for
    /// that much less than the preview showed.
    pub async fn is_named_as_left_out(&mut self, run: &str, n: usize, membership: &str, amount: i64) -> Result<()> {
        let page = self.get(&format!("/v1/billing/runs/{run}/items?limit=200")).await?;
        let item = list(&page["items"]).iter().find(|i| i["account_id"] == self.account(n)).with_context(|| format!("the run does not know Ada{n}"))?;
        let named: Vec<&Value> = list(&item["changes"]).iter().filter(|c| c["kind"] == "left_out").collect();
        ensure!(
            matches!(named.as_slice(), [one] if one["membership_id"] == membership && one["amount_minor"] == -amount),
            "{amount} of Ada{n} was left out, and the run names {named:?}"
        );
        self.named_left_out.insert((run.to_owned(), self.account(n).to_owned()), amount);
        Ok(())
    }

    /// The last day of one membership of a member who may have several. None takes it back.
    pub async fn ends_the_one(&self, membership: &str, last: Option<&str>) -> Result<()> {
        let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1::uuid").bind(membership).fetch_one(&self.pool).await?;
        let change = match last {
            Some(day) => json!({ "kind": "cancel", "last_day": day, "reason": "They asked for it", "waive": true }),
            None => json!({ "kind": "extend", "ends_on": null, "reason": "They asked for it" }),
        };
        self.post_version(FINANCE, "POST", &format!("/v1/memberships/{membership}/changes"), version.into(), change).await?.done()?;
        self.quiet().await
    }

    /// What is on the list for a member, all months together.
    pub async fn waits_in_all(&self, n: usize) -> Result<i64> {
        Ok(self.waits_for(n).await?.iter().map(|u| u.amount).sum())
    }

    /// Days that could slip through are billed once or on the list, and never on neither. A person bills what is listed, and
    /// then exactly this much was taken.
    pub async fn is_billed_or_listed(&mut self, n: usize, owes: i64) -> Result<()> {
        let (billed, waits) = (self.billed_in_all(self.account(n)).await?, self.waits_for(n).await?);
        let open: i64 = waits.iter().map(|u| u.amount).sum();
        ensure!(billed + open >= owes, "ON NO LIST AND ON NO BILL: Ada{n} owes {owes} in all, {billed} is billed, and the list says {waits:?}");
        ensure!(billed + open == owes, "TWICE: Ada{n} owes {owes} in all, {billed} is billed, and the list says {waits:?}");
        for one in waits {
            // One card is charged once a day.
            self.days(1).await?;
            self.is_billed_and_paid(&one).await?;
        }
        ensure!(self.waits_for(n).await?.is_empty(), "a person billed them, and the list still has {:?}", self.waits_for(n).await?);
        self.has_paid_exactly(n, owes).await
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
        self.has_paid_all_but(n, amount, 0).await
    }

    /// They were billed this much, and paid all of it but what the club gave up on.
    pub async fn has_paid_all_but(&self, n: usize, amount: i64, given_up: i64) -> Result<()> {
        let (took, billed, credit) = (self.took(n).await?, self.billed_in_all(self.account(n)).await?, self.credit_of(n).await?);
        ensure!(
            (took, billed, credit) == (amount - given_up, amount, 0),
            "payer {n} owes {amount} in all, and {given_up} of it was written off. {took} was taken, {billed} was billed, and {credit} of credit is left over"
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

/// Three members were left out in March, one of them with an extra, and each says when they leave. Until April comes, last days
/// move, runs come, and a person bills or lets go what is listed, in any order. Then everybody stays after all.
///
/// Whoever has no last day owes the whole month, so at every step the days on their bills and the list have to come to just that.
///
/// Whatever was done on the way, what each was billed and what was given up have to come to the whole price then. That needs no
/// knowledge of how Harbor counts the days of a month.
pub async fn lives(seed: u64) -> Result<()> {
    let mut dice = Dice::new(seed);
    eprintln!("PROOF_SEED={seed}");
    let mut w = World::open(vec![Member::card(); IN_TIME + 1]).await?;
    w.leaves_out(&[0, 1, 2]).await?;
    w.takes_an_extra(2).await?;
    for n in 0..IN_TIME {
        let day = w.today()? + Days::new(3 + dice.below(8));
        eprintln!("the last day of Ada{n} is {day}");
        w.last_day(n, Some(day)).await?;
    }
    while w.today()? < "2031-03-20".parse()? {
        let (n, today) = (dice.below(IN_TIME as u64) as usize, w.today()?);
        let what = dice.below(10);
        match what {
            0..=3 => {
                let day = (dice.below(5) > 0).then(|| today + Days::new(2 + dice.below(8)));
                eprintln!("{today}: the last day of Ada{n} is {day:?}");
                w.last_day(n, day).await?;
            }
            4 => {
                eprintln!("{today}: a run");
                w.bill().await?;
            }
            5 => {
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
                eprintln!("{today}: {} {about:?}", if what < 8 { "let go" } else { "billed by hand" });
                if what < 8 { w.is_given_up(&about).await? } else { w.is_billed_and_paid(&about).await? }
            }
        }
        w.a_whole_month_adds_up(what == 4).await?;
        w.nobody_leaves_tomorrow().await?;
        w.days(1).await?;
    }
    for n in 0..IN_TIME {
        w.last_day(n, None).await?;
    }
    w.a_whole_month_adds_up(false).await?;
    // In some worlds nobody bills April. The run of May does not look at March, so what it does not bill has to be on the list.
    let no_april = dice.below(3) == 0;
    while w.today()? < if no_april { "2031-05-02" } else { "2031-04-02" }.parse()? {
        w.days(1).await?;
    }
    w.bill().await?;
    w.rest().await?;
    if no_april {
        eprintln!("nobody billed April");
        for n in 0..=IN_TIME {
            let t = &w.told[n];
            w.is_billed_or_listed(n, 3 * t.monthly + t.owed_besides - t.forgiven).await?;
        }
        return w.proven().await;
    }
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the list has {:?}", w.not_billed().await?);
    for n in 0..=IN_TIME {
        let t = &w.told[n];
        w.has_paid_exactly(n, 2 * t.monthly + t.owed_besides - t.forgiven).await?;
    }
    w.proven().await
}

impl World {
    /// Whoever has no last day owes all of March, so each day of it is on a bill, let go or on the list. Days that a run gave back
    /// while an earlier day was the last stay on their bill, and the next run takes the money for them again.
    async fn a_whole_month_adds_up(&self, after_a_run: bool) -> Result<()> {
        for n in 0..IN_TIME {
            let sql = "SELECT id, ends_on FROM memberships.membership WHERE account_id = $1::uuid";
            let (membership, last): (Uuid, Option<NaiveDate>) = sqlx::query_as(sql).bind(self.account(n)).fetch_one(&self.pool).await?;
            if last.is_some() {
                continue;
            }
            let t = &self.told[n];
            let (owes, billed, waits) = (t.monthly + t.owed_besides - t.forgiven, self.billed_in_all(self.account(n)).await?, self.waits_in_all(n).await?);
            let sql = "SELECT coalesce(sum(last_day - first_day + 1) FILTER (WHERE addon_id IS NULL), 0)::bigint, coalesce(sum(last_day - first_day + 1) FILTER (WHERE addon_id IS NOT NULL), 0)::bigint
                 FROM billing.billed_days WHERE membership_id = $1 AND first_day >= '2031-03-01' AND last_day <= '2031-03-31'";
            let (days, of_the_extra): (i64, i64) = sqlx::query_as(sql).bind(membership).fetch_one(&self.pool).await?;
            let worth = plain::part(PRICE, days, 31) + plain::part(EXTRA, of_the_extra, 31);
            let off = worth + waits - owes;
            ensure!(
                off >= -CENTS,
                "ON NO LIST AND ON NO BILL: Ada{n} owes {owes} for the whole month. {worth} is for days with a bill, and {waits} is on the list"
            );
            ensure!(off <= CENTS, "TWICE: Ada{n} owes {owes} for the whole month. {worth} is for days with a bill, and {waits} is on the list");
            ensure!(billed <= worth + CENTS, "Ada{n} was billed {billed} for days that cost {worth}");
            ensure!(!after_a_run || billed >= worth - CENTS, "a run came, and Ada{n} was billed {billed} for days that cost {worth}");
        }
        Ok(())
    }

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
