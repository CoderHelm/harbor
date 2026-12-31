//! An installation that lived for a while under the release from before, and is updated. That release
//! is the real program too, built from the last commit that had only the first database steps.

use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::bank::{Charge, Event, State};
use crate::beside::Before;
use crate::person::Press;
use crate::relay::Cut;
use crate::world::{KEY, Member, Reply, World, list, string};

/// How many statements further the update comes each time before the power goes.
const FURTHER: u64 = 2;
/// After so many tries the older release runs for a day on what is there by then.
const A_DAY_BETWEEN: u64 = 5;

impl World {
    /// A club that Harbor runs, under the release from before. It pays through Stripe.
    pub async fn open_under_the_older(members: Vec<Member>) -> Result<Self> {
        let mut w = Self::made(members, None).await?;
        w.pays_through_stripe().await?;
        w.older = true;
        w.settle_in().await?;
        Ok(w)
    }

    /// The same under this release.
    pub async fn open_with_stripe(members: Vec<Member>) -> Result<Self> {
        let mut w = Self::made(members, None).await?;
        w.pays_through_stripe().await?;
        w.settle_in().await?;
        Ok(w)
    }

    /// A club beside its old system, whose cards are at Stripe.
    pub async fn open_beside_with_stripe(members: Vec<Member>) -> Result<Self> {
        let mut old = Before::of(&members);
        old.at = "stripe";
        let mut w = Self::made(members, Some(old)).await?;
        w.pays_through_stripe().await?;
        w.settle_in().await?;
        w.bills_march_there().await?;
        Ok(w)
    }

    pub(crate) async fn pays_through_stripe(&mut self) -> Result<()> {
        let proxy: Option<String> = self.http.get(format!("{}/bank/proxy", self.provider.url)).send().await?.json().await?;
        let proxy = proxy.context("the stand-in provider has no proxy. PROOF_STRIPE_CERT and PROOF_STRIPE_KEY are not set")?;
        if let Some(cloud) = self.cloud() {
            cloud.goes_out_by(&proxy);
        }
        self.proxy = Some(proxy);
        Ok(())
    }

    /// A club that was brought over under the release from before, and that Harbor never billed. The
    /// system from before charges everybody, and has done so for March.
    pub async fn open_brought_over(members: Vec<Member>) -> Result<Self> {
        let old = Before::of(&members);
        let mut w = Self::made(members, Some(old)).await?;
        w.older = true;
        w.settle_in().await?;
        w.is_charged_there().await?;
        w.follow().await.context("bringing the files of that run")?;
        Ok(w)
    }

    /// Such a club is updated, is connected to the provider, and somebody begins to move it.
    pub async fn is_updated_and_begins_to_move(&mut self) -> Result<()> {
        self.update().await?;
        self.connect().await.context("connecting the provider after the update")?;
        self.deliver().await?;
        // A file that comes in says as well who charges, so what the update said has to hold before that.
        for n in 0..self.told.len() {
            self.harbor_tries_to_charge(n).await.context("after the update, before a file came")?;
        }
        self.follow().await.context("bringing the same files after the update")?;
        self.plans_the_move().await
    }

    /// Stops the release from before and starts this one, which changes the database first.
    pub async fn update(&mut self) -> Result<()> {
        ensure!(self.older, "it is updated already");
        self.power_cut().await?;
        self.older = false;
        self.start().await.context("starting Harbor after an update")
    }

    /// Puts the release from before back on the database that has gone on.
    pub async fn take_back(&mut self) -> Result<()> {
        ensure!(!self.older, "there is nothing to take back");
        self.power_cut().await?;
        self.older = true;
        self.start().await.context("starting the release from before on a newer database")
    }

    /// One of the two servers is of the new release, and the other is still at work, which does the
    /// work of the night either after the new one has started or at the same moment.
    pub async fn one_is_updated_while_the_other_works(&mut self, at_once: bool) -> Result<()> {
        ensure!(self.older && self.harbor.len() == 2, "both are updated already");
        let mut gone = self.harbor.remove(1);
        gone.child.kill().await?;
        self.doors.remove(1);
        if at_once {
            let work = self.harbor()?.arg("tidy").stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            self.older = false;
            self.start_one().await?;
            // Changing the tables under it may have stopped it. What it did until then is what counts.
            work.wait_with_output().await?;
        } else {
            self.older = false;
            self.start_one().await?;
            self.older = true;
            let worked = self.nightly().await;
            self.older = false;
            worked.context("the work of the night by the release from before, beside the new one")?;
        }
        self.deliver().await.map(drop)
    }

    /// Staff charge a member by way of the server that is not updated yet.
    pub async fn charge_at_the_older(&self, n: usize, amount: i64) -> Result<Value> {
        let from = self.now()?;
        let body = json!({ "account_id": self.account(n), "amount_minor": amount, "how": "stored" });
        let ask = self
            .ask(0, "POST", "/v1/payments")?
            .header("cookie", self.signed_in(0).await?)
            .header("x-harbor-request", "1")
            .header("idempotency-key", uuid::Uuid::new_v4().to_string());
        let said = ask.json(&body).send().await?;
        let status = said.status().as_u16();
        let said = Reply { to: "POST /v1/payments at the older server".into(), status, body: said.json().await.unwrap_or(Value::Null) };
        let asked = self.asked_since(n, from).await?;
        said.done().with_context(|| format!("the provider was asked {} times: {asked:?}", asked.len()))
    }

    /// Staff charge a member by way of the server that is not updated yet. The provider has taken the money
    /// and has not answered when the other server is updated. Gives what the staff are told in the end.
    pub async fn one_is_updated_before_the_provider_answers(&mut self, n: usize, amount: i64) -> Result<Reply> {
        ensure!(self.older && self.harbor.len() == 2, "both are updated already");
        let from = self.now()?;
        self.bank(Event::AnswersWait { on: true }).await?;
        let body = json!({ "account_id": self.account(n), "amount_minor": amount, "how": "stored" });
        let ask = self
            .ask(0, "POST", "/v1/payments")?
            .header("cookie", self.signed_in(0).await?)
            .header("x-harbor-request", "1")
            .header("idempotency-key", uuid::Uuid::new_v4().to_string());
        let press = tokio::spawn(ask.json(&body).send());
        for _ in 0..200 {
            if !self.asked_since(n, from).await?.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        ensure!(self.asked_since(n, from).await?.len() == 1, "the provider was not asked, so nothing waits for its answer");
        let mut gone = self.harbor.remove(1);
        gone.child.kill().await?;
        self.doors.remove(1);
        self.older = false;
        self.start_one().await?;
        ensure!(!press.is_finished(), "the answer came before the update, so this story shows nothing");
        self.bank(Event::AnswersWait { on: false }).await?;
        let said = press.await??;
        let status = said.status().as_u16();
        Ok(Reply { to: "POST /v1/payments at the older server".into(), status, body: said.json().await.unwrap_or(Value::Null) })
    }

    /// The last server of the release from before is gone, and nothing was started for it.
    pub async fn the_older_stops(&mut self) -> Result<()> {
        ensure!(self.harbor.len() == 2, "there is no older one beside a new one");
        let mut gone = self.harbor.remove(0);
        gone.child.kill().await?;
        self.doors.remove(0);
        Ok(())
    }

    /// A second server of the new release, which looks at the database as every start does.
    pub async fn another_starts(&mut self) -> Result<()> {
        self.start_one().await
    }

    /// Updates while the power goes at one statement after the other, until an update comes to its
    /// end. In between the release from before is put back for a day. Gives how often the power went.
    pub async fn update_through_power_cuts(&mut self) -> Result<u64> {
        self.power_cut().await?;
        for n in 1..200 {
            self.older = false;
            self.relay.cut(Some(if n % 2 == 0 { Cut::After(FURTHER * n) } else { Cut::Before(FURTHER * n) }));
            let mut update = self.harbor()?;
            update.arg("migrate").env("DATABASE_URL", &self.relayed).stdout(Stdio::null()).stderr(Stdio::null());
            let mut update = update.spawn().context("the update did not start")?;
            let ended = tokio::select! {
                off = self.relay.went_off(Duration::from_secs(120)) => {
                    ensure!(off, "the update hung");
                    None
                }
                ended = update.wait() => Some(ended?),
            };
            if ended.is_none() {
                update.kill().await?;
            }
            self.relay.on();
            if let Some(ended) = ended {
                ensure!(ended.success(), "the update failed after the power went {} times: {ended}", n - 1);
                self.start().await?;
                return Ok(n - 1);
            }
            if n == A_DAY_BETWEEN {
                self.older = true;
                self.start().await.context("starting the release from before after half an update")?;
                self.days(1).await.context("a day of the release from before after half an update")?;
                self.power_cut().await?;
            }
        }
        bail!("the update never came to its end")
    }

    // ------------------------------------------------------------- the provider

    pub fn now(&self) -> Result<DateTime<Utc>> {
        self.clock.now()
    }

    /// What the provider was asked for about a member's stored methods since then, by Harbor.
    pub async fn asked_since(&self, n: usize, from: DateTime<Utc>) -> Result<Vec<Charge>> {
        let id = self.shopper(n);
        Ok(self.book().await?.charges.into_iter().filter(|c| c.shopper == id && c.asked_by == KEY && c.at >= from).collect())
    }

    /// The same as how each of them ended.
    pub async fn ended_since(&self, n: usize, from: DateTime<Utc>) -> Result<Vec<(State, i64)>> {
        Ok(self.asked_since(n, from).await?.into_iter().map(|c| (c.state, c.amount)).collect())
    }

    /// Every bank debit that is on its way arrives.
    pub async fn debits_arrive(&self) -> Result<()> {
        for c in self.book().await?.charges.iter().filter(|c| c.state == State::Pending) {
            self.bank(Event::Settle { payment: c.psp.clone() }).await?;
        }
        self.deliver().await.map(drop)
    }

    /// A debit that had arrived is taken back by the bank of the payer.
    pub async fn debit_returns(&self, payment: &str) -> Result<()> {
        self.bank(Event::Chargeback { payment: payment.into(), reason: "insufficient_funds".into() }).await?;
        self.bank(Event::DisputeLost { payment: payment.into() }).await?;
        self.deliver().await.map(drop)
    }

    // ------------------------------------------------------------- what people see

    /// Why a member is not charged by itself, as the list of who owes something says it.
    pub async fn why_held(&self, n: usize) -> Result<String> {
        let debt = self.debt(n).await?;
        ensure!(debt["needs_person"] == true, "nobody is asked to do something about them: {debt}");
        debt["cannot_charge"].as_str().map(Into::into).with_context(|| format!("no reason is given: {debt}"))
    }

    /// Somebody at the desk looks at what is held for a member and lets charges go on.
    pub async fn lets_go_on(&self, n: usize) -> Result<()> {
        let held = self.to_decide(n).await?;
        ensure!(!held.is_empty(), "nothing waits for a decision about this member");
        let who = self.sign_in().await?;
        for f in held {
            let decide =
                Press::new(format!("/v1/billing/failures/{}", string(&f, "/payment_id")), json!({ "action": "allow", "reason": "The payer was asked" }));
            self.press(&who, &decide).await?.done()?;
        }
        Ok(())
    }

    /// What a run says about a member.
    pub async fn note_of(&self, run: &str, n: usize) -> Result<String> {
        let page = self.get(&format!("/v1/billing/runs/{run}/items?limit=200")).await?;
        let item = list(&page["items"]).iter().find(|i| i["account_id"] == self.account(n)).context("this member is not in the run")?;
        Ok(string(item, "/note"))
    }
}
