//! Payers that are a company, with no person behind them.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use chrono::{Days, NaiveDate};
use serde_json::json;

use crate::bank::Event;
use crate::plain;
use crate::world::{FINANCE, Told, World, list, number, says, string, token};

impl World {
    /// A new company pays an amount of every bill of a member from the first month on that is not
    /// billed yet. It types its card or bank account into the provider's page. Gives its number
    /// among the payers.
    pub async fn company_pays(&mut self, member: usize, amount: i64, method: &str) -> Result<usize> {
        self.company_pays_from(None, member, amount, method).await
    }

    /// The same from a day on, and not from the first month that nobody has billed.
    pub async fn company_pays_from(&mut self, from: Option<NaiveDate>, member: usize, amount: i64, method: &str) -> Result<usize> {
        let (membership,): (String,) = sqlx::query_as("SELECT id::text FROM memberships.membership WHERE account_id = $1::uuid")
            .bind(self.account(member))
            .fetch_one(&self.pool)
            .await
            .context("looking up what the company pays for")?;
        self.company_pays_for(&membership, from, member, amount, method).await
    }

    /// The same for one membership of a member who may have several.
    pub async fn company_pays_for(&mut self, membership: &str, from: Option<NaiveDate>, member: usize, amount: i64, method: &str) -> Result<usize> {
        let n = self.told.len();
        let name = format!("Company{n}");
        // It is there already when Harbor refused its part before.
        let known: Option<(String,)> = sqlx::query_as("SELECT id::text FROM people.company WHERE name = $1").bind(&name).fetch_optional(&self.pool).await?;
        let company = match known {
            Some((id,)) => id,
            None => string(&self.post_as(FINANCE, "/v1/companies", json!({ "name": name })).await?.done()?, "/id"),
        };
        let first = match (from, self.billed) {
            (Some(day), _) => day,
            (None, Some(through)) => through + Days::new(1),
            (None, None) => self.today()?.format("%Y-%m-01").to_string().parse()?,
        };
        let part = json!({ "membership_id": membership, "company_id": company, "amount_minor": amount, "starts_on": first });
        self.post_as(FINANCE, "/v1/billing/splits", part).await?.done().context("the company's part")?;
        let account = self.post("/v1/billing/accounts", json!({ "club_id": self.club, "company_id": company })).await?.done()?;
        let account = string(&account, "/id");

        // A company gets its bills to pay by itself unless somebody says that Harbor charges it.
        let path = format!("/v1/billing/accounts/{account}");
        let version = number(&self.get(&path).await?, "/version");
        let charge = json!({ "collect": "charge", "terms_days": null, "po_number": null });
        self.post_version(FINANCE, "PATCH", &path, version, charge).await?.done().context("the company is to be charged")?;

        let kind = if method == "visa" { "card" } else { "bank" };
        self.open_page(&account, kind).await?;
        self.bank(Event::StoredOnPage { token: token(n), method: method.into(), last_four: format!("100{n}") }).await?;
        self.deliver().await?;
        let now = self.get(&format!("/v1/billing/accounts/{account}")).await?;
        ensure!(now["way_to_pay"] == "chosen", "the company's {kind} is not what pays: {now}");

        // Months that are billed already had another price for the member.
        let begins: NaiveDate = "2031-03-01".parse()?;
        let before = self.billed.map_or(0, |through| plain::months(amount, begins, through));
        self.told[member].monthly -= amount;
        self.told[member].owed_besides += before;
        self.told.push(Told {
            name,
            // Harbor calls a payer by its own number at the provider.
            shopper: account.clone(),
            pays_for: Some(member),
            account,
            monthly: amount,
            owed_besides: -before,
            with_harbor: true,
            ..Told::default()
        });
        Ok(n)
    }

    /// Asks for a page on which a card or bank account is typed in, and waits for its address the
    /// way Harbor's own pages do: with a queue in between it comes after the first answer.
    pub async fn open_page(&self, account: &str, kind: &str) -> Result<()> {
        let mut ask = json!({ "kind": kind });
        // Some versions of Harbor want to know which words the payer read and agreed to.
        let words = self.send(0, "GET", &format!("/v1/billing/accounts/{account}/agreements"), &[], None).await?;
        if words.status == 200 {
            ask["agreed"] = words.done()?[kind]["version"].clone();
        }
        let mut page = self.at_the_desk(&format!("/v1/billing/accounts/{account}/methods"), ask).await?.done()?;
        for _ in 0..600 {
            if page["state"] != "asked" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            page = self.get(&format!("/v1/billing/setups/{}", string(&page, "/id"))).await?;
        }
        ensure!(page["state"] == "ready" && page["url"].is_string(), "there was no page for a {kind} within a minute: {page}");
        Ok(())
    }

    /// The names of the lists on which a payer is today, for a story that wants one of them.
    pub async fn lists_with(&self, n: usize) -> Result<Vec<String>> {
        let books = self.books().await?;
        let payer = books.payers.into_iter().find(|p| p.name == self.told[n].name).context("this payer is in no book")?;
        Ok(payer.listed)
    }

    /// What the payments of a payer say that a person has to look at.
    pub async fn to_look_at(&self, n: usize) -> Result<Vec<String>> {
        let page = self.get(&format!("/v1/payments?club_id={}&account_id={}&state=look&limit=200", self.club, self.account(n))).await?;
        Ok(list(&page["payments"]).iter().map(says).collect())
    }
}
