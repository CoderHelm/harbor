//! A payer who gets a link and pays by themselves on the provider's page.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::bank::{Event, Next, State};
use crate::page::{Habits, OnPage};
use crate::relay::Cut;
use crate::stands::Asked;
use crate::world::{Reply, World, list, number, string};

impl World {
    /// Staff make a link for a member who owes something. Gives what follows the # in it.
    pub async fn link_to_pay(&mut self, n: usize, kind: &str, habits: Habits) -> Result<String> {
        let made = self.asks_for_link(n, kind, habits).await?.done()?;
        Ok(string(&made, "/url").split_once('#').context("the link has no secret")?.1.to_string())
    }

    /// The same, whatever the answer is.
    pub async fn asks_for_link(&mut self, n: usize, kind: &str, habits: Habits) -> Result<Reply> {
        self.bank(Event::PageHabits(habits)).await?;
        self.pages = true;
        self.post(&format!("/v1/billing/accounts/{}/pay-link", self.account(n)), json!({ "kind": kind })).await
    }

    /// The payer's browser asks. It has no session and no key.
    async fn payer_asks(&self, what: &str, secret: &str) -> Result<Value> {
        let said = self.payer_sends(what, json!({ "secret": secret })).await?;
        ensure!(said.status == 200, "{what} was answered {}: {}", said.status, said.body);
        Ok(said.body)
    }

    /// The same, whatever the answer is.
    pub async fn payer_sends(&self, what: &str, body: Value) -> Result<Reply> {
        let to = format!("/v1/method-links/{what}");
        let _asked = Asked::new(format!("POST {to}"));
        let said = self.ask(0, "POST", &to)?.json(&body).send().await?;
        let status = said.status().as_u16();
        Ok(Reply { to, status, body: serde_json::from_slice(&said.bytes().await?).unwrap_or(Value::Null) })
    }

    /// Staff make a link with which a member can store a card. Gives the whole link.
    pub async fn link_for_a_card(&self, n: usize) -> Result<String> {
        let what = json!({ "account_ids": [self.account(n)], "kind": "card" });
        let made = self.post(&format!("/v1/clubs/{}/method-links", self.club), what).await?.done()?;
        ensure!(list(&made).len() == 1, "one link was asked for: {made}");
        Ok(string(&made, "/0/url"))
    }

    /// The host name of this club, when it shares its server with others.
    pub fn host(&self) -> &str {
        self.host.as_deref().unwrap_or_default()
    }

    /// Presses the button behind a link once, and gives how the link stands when Harbor knows.
    pub async fn open_link(&self, secret: &str) -> Result<Value> {
        let mut now = self.payer_asks("open", secret).await?;
        self.quiet().await?;
        for _ in 0..100 {
            if now["state"] != "asked" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            now = self.payer_asks("read", secret).await?;
        }
        Ok(now)
    }

    /// How many statements it takes until there is a page.
    pub async fn statements_to_open(&self, secret: &str) -> Result<u64> {
        let before = self.relay.statements();
        self.page_behind(secret).await?;
        Ok(self.relay.statements() - before)
    }

    /// Presses the button behind a link while the power goes at one of the statements, and starts
    /// Harbor again. Gives false when the page was there before it came to that statement.
    pub async fn open_link_through_a_power_cut(&mut self, secret: &str, cut: Cut) -> Result<bool> {
        self.relay.cut(Some(cut));
        let off = tokio::select! {
            off = self.relay.went_off(Duration::from_secs(30)) => off,
            opened = self.open_link(secret) => {
                opened?;
                false
            }
        };
        self.power_cut().await?;
        self.start().await?;
        Ok(off)
    }

    /// The address of the page behind a link.
    pub async fn page_behind(&self, secret: &str) -> Result<String> {
        let now = self.open_link(secret).await?;
        ensure!(now["state"] == "ready", "there is no page to go to: {now}");
        Ok(string(&now, "/url"))
    }

    /// The page they have open asks for all that is owed, although this much came twice before and is their credit.
    pub async fn opened_beside_undecided(&mut self, n: usize, amount: i64) -> Result<()> {
        let all = self.payments(n).await?;
        let pages: Vec<_> = all.iter().filter(|p| p["cause"] == "link").collect();
        ensure!(pages.len() == 1, "{} payments belong to one page", pages.len());
        self.asked_beside_undecided(n, &string(pages[0], "/id"), amount).await
    }

    /// This payment asks for all that is owed, although this much came twice before and is their credit. That is right only while
    /// a list shows it, no more and no less, and nobody has said what becomes of it. No other payment is excused.
    pub async fn asked_beside_undecided(&mut self, n: usize, payment: &str, amount: i64) -> Result<()> {
        let listed = self.get(&format!("/v1/payments?club_id={}&account_id={}&state=look&limit=200", self.club, self.account(n))).await?;
        let shown: i64 = list(&listed["payments"]).iter().map(|p| number(p, "/twice_minor")).sum();
        ensure!(shown == amount, "{amount} came twice and waits for a person, they are asked for all of the next bill, and the list shows {shown}");
        self.undecided.insert(payment.into(), (amount, self.clock.now()?));
        Ok(())
    }

    /// The same where other money of theirs lies there as well: only what this one payment brought twice waits.
    pub async fn asked_beside_this(&mut self, n: usize, payment: &str, twice: &str, amount: i64) -> Result<()> {
        let listed = self.get(&format!("/v1/payments?club_id={}&account_id={}&state=look&limit=200", self.club, self.account(n))).await?;
        let shown = list(&listed["payments"]).iter().find(|p| p["id"] == twice).map(|p| number(p, "/twice_minor"));
        ensure!(shown == Some(amount), "{amount} came twice and waits for a person, and the list shows {shown:?} for it");
        self.undecided.insert(payment.into(), (amount, self.clock.now()?));
        Ok(())
    }

    pub async fn comes_back(&self, secret: &str) -> Result<Value> {
        let now = self.payer_asks("back", secret).await?;
        self.quiet().await?;
        Ok(now)
    }

    /// The payer is back and presses again and again. Harbor may say no, and it has to say something.
    pub async fn is_impatient(&self, secret: &str) -> Result<()> {
        let said = self.payer_sends("back", json!({ "secret": secret })).await?;
        ensure!(said.status < 500, "coming back was answered {}", said.status);
        Ok(())
    }

    /// What the payer does on the page, and whether the page let them.
    pub async fn on_page(&self, url: &str, how: OnPage) -> Result<bool> {
        let event = Event::OnPage { url: url.into(), how };
        let said = self.http.post(format!("{}/bank/happen", self.provider.url)).json(&event).send().await?;
        match said.status().as_u16() {
            204 => Ok(true),
            409 => Ok(false),
            other => bail!("the page answered {other}: {}", said.text().await?),
        }
    }

    /// What happens to the next requests for a page, or to those that close one.
    pub async fn next_at(&self, name: &str, what: Vec<Next>) -> Result<()> {
        self.bank(Event::Next { token: name.into(), what }).await
    }

    /// Whether Harbor still waits for what a member pays on a page.
    pub async fn waits_for_a_page(&self, n: usize) -> Result<bool> {
        Ok(self.open_pages(n).await?.next().is_some())
    }

    async fn open_pages(&self, n: usize) -> Result<impl Iterator<Item = String>> {
        let open = |p: &Value| p["cause"] == "link" && matches!(string(p, "/state").as_str(), "sent" | "unknown" | "pending");
        Ok(self.payments(n).await?.into_iter().filter(open).map(|p| string(&p, "/id")))
    }

    /// Harbor asks after every open page. On AWS a clock starts that. A server does it once a
    /// minute by itself, and here somebody presses the button for it, so that no story waits so long.
    pub async fn pages_are_asked_about(&self) -> Result<()> {
        if let Some(cloud) = self.cloud() {
            cloud.invoke("worker", &json!({ "job": "follow" })).await?;
            return cloud.quiet().await;
        }
        for n in 0..self.told.len() {
            for payment in self.open_pages(n).await? {
                self.ask_again(&payment).await?;
            }
        }
        Ok(())
    }

    /// The same without anybody pressing.
    pub async fn regular_work(&self) -> Result<()> {
        if self.cloud().is_some() {
            return self.pages_are_asked_about().await;
        }
        if let Some(house) = &self.house {
            // It comes once an hour to all the teams, and at once when the server starts.
            house.shut().await?;
            return house.open().await;
        }
        tokio::time::sleep(Duration::from_secs(65)).await;
        Ok(())
    }

    /// Time goes by, and Harbor asks after the pages every half hour.
    pub async fn half_hours(&self, times: u32) -> Result<()> {
        for _ in 0..times {
            self.minutes(31)?;
            self.pages_are_asked_about().await?;
        }
        Ok(())
    }

    /// The payer paid, or was charged, at a moment when Harbor could no longer prevent it. It has to be shown.
    pub fn paid_late(&mut self, n: usize, amount: i64) {
        self.told[n].paid_late += amount;
    }

    /// How often the provider took money from one payer, whoever asked for it.
    pub async fn times_taken_from(&self, n: usize) -> Result<usize> {
        let shopper = self.shopper(n);
        Ok(self.book().await?.charges.iter().filter(|c| c.state == State::Taken && c.shopper == shopper).count())
    }

    /// How often the provider took money in this story.
    pub async fn times_taken(&self) -> Result<usize> {
        Ok(self.book().await?.charges.iter().filter(|c| c.state == State::Taken).count())
    }
}
