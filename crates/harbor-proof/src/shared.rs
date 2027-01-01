//! One membership that several pay for. A fixed amount is agreed for a month, so whoever pays it pays it once, however many bills
//! the month comes in, and whoever pays the rest pays all that is left.

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::plain;
use crate::world::{FINANCE, PRICE, World, list, number};

impl World {
    async fn membership_of(&self, n: usize) -> Result<String> {
        let sql = "SELECT id::text FROM memberships.membership WHERE account_id = $1::uuid";
        Ok(sqlx::query_scalar(sql).bind(self.account(n)).fetch_one(&self.pool).await?)
    }

    pub(crate) async fn plan_by_the_month(&self) -> Result<Uuid> {
        Ok(sqlx::query_scalar("SELECT id FROM catalog.plan WHERE billing_cadence = 'monthly'").fetch_one(&self.pool).await?)
    }

    /// Somebody who pays by the year goes over to the plan that is paid by the month.
    pub async fn pays_by_the_month_from(&self, n: usize, day: &str) -> Result<()> {
        self.is_for_sale_at(&self.club, "USD").await?;
        let plan = self.plan_by_the_month().await?;
        self.changes(n, json!({ "kind": "change_plan", "plan_id": plan, "price_minor": PRICE, "price_reason": "staff_override", "on": day })).await
    }

    /// The newest change to a membership is undone.
    pub async fn takes_the_last_change_back(&self, n: usize) -> Result<()> {
        let sql = "SELECT c.id::text, m.version FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id
             WHERE m.account_id = $1::uuid ORDER BY c.made_at DESC, c.id DESC LIMIT 1";
        let (change, version): (String, i32) = sqlx::query_as(sql).bind(self.account(n)).fetch_one(&self.pool).await.context("the change to undo")?;
        self.post_version(FINANCE, "POST", &format!("/v1/membership-changes/{change}/undo"), version.into(), json!({})).await?.done()?;
        self.quiet().await
    }

    /// Whom the check after a run names because they were billed more than their fixed amount, and how much more.
    pub async fn is_above_a_fixed_amount(&self, run: &str) -> Result<Vec<(usize, i64)>> {
        let check = self.get(&format!("/v1/billing/runs/{run}/check")).await?;
        let one = |l: &Value| {
            let who = self.told.iter().position(|t| l["account_id"] == t.account.as_str()).with_context(|| format!("nobody here has this account: {l}"))?;
            Ok((who, number(l, "/amount_minor")))
        };
        list(&check["listed"]).iter().filter(|l| l["reason"] == "fixed_above").map(one).collect()
    }

    /// The club gives a payer credit, and says that it is for the membership of this member.
    pub async fn gives_credit_for(&mut self, payer: usize, n: usize, amount: i64) -> Result<()> {
        let what = json!({ "amount_minor": amount, "reason": "Billed twice", "membership_id": self.membership_of(n).await? });
        self.at_the_desk(&format!("/v1/billing/accounts/{}/credit", self.account(payer)), what).await?.done()?;
        self.told[payer].goodwill += amount;
        Ok(())
    }

    /// Another member pays this many percent of the membership of a member.
    pub async fn split_percent(&self, n: usize, other: usize, percent: i64, from: &str) -> Result<()> {
        let part =
            json!({ "membership_id": self.membership_of(n).await?, "person_id": self.told[other].person, "share_ppm": percent * 10_000, "starts_on": from });
        self.post_as(FINANCE, "/v1/billing/splits", part).await?.done().map(drop)
    }

    /// The fixed amount that somebody pays for a member is another one from a day on.
    pub async fn pays_another_amount(&self, n: usize, other: usize, amount: i64, from: &str) -> Result<()> {
        let sql = "SELECT id::text, version FROM billing.split WHERE membership_id = $1::uuid AND account_id = $2::uuid AND ends_on IS NULL";
        let (part, version): (String, i32) =
            sqlx::query_as(sql).bind(self.membership_of(n).await?).bind(self.account(other)).fetch_one(&self.pool).await.context("the part they pay")?;
        self.post_version(FINANCE, "POST", &format!("/v1/billing/splits/{part}"), version.into(), json!({ "from": from, "amount_minor": amount }))
            .await?
            .done()?;
        self.quiet().await
    }

    /// Each payer was billed exactly this much so far, less what was taken off again.
    pub async fn are_billed(&self, when: &str, these: &[(usize, i64)]) -> Result<()> {
        let mut billed = Vec::new();
        for (n, _) in these {
            billed.push((*n, self.billed_in_all(self.account(*n)).await?));
        }
        ensure!(billed == these, "{when} each payer owes {these:?} in all, and they were billed {billed:?}");
        Ok(())
    }

    /// Staff take something off the newest bill of a payer, or all of it.
    pub async fn takes_off_the_newest_bill(&self, n: usize, amount: Option<i64>) -> Result<()> {
        let sql = "SELECT id::text FROM billing.invoice WHERE account_id = $1::uuid AND kind = 'invoice' ORDER BY created_at DESC, id DESC LIMIT 1";
        let bill: String = sqlx::query_scalar(sql).bind(self.account(n)).fetch_one(&self.pool).await.context("their newest bill")?;
        let what = json!({ "amount_minor": amount, "reason": "Agreed with the manager" });
        self.at_the_desk(&format!("/v1/invoices/{bill}/credit"), what).await?.done().map(drop)
    }

    /// What a payer owes from the first day of the story until now, as the story worked it out.
    pub fn owes_in_all(&mut self, n: usize, amount: i64) -> Result<()> {
        let first: NaiveDate = "2031-03-01".parse()?;
        let t = &mut self.told[n];
        let months = self.billed.map_or(0, |through| plain::months(t.monthly, first, through));
        t.owed_besides = amount - months + t.forgiven;
        Ok(())
    }

    /// All that the bills of a club ask of a person, less every credit note.
    pub async fn is_billed_at(&self, club: &str, n: usize) -> Result<i64> {
        let sql = "SELECT coalesce(sum(CASE i.kind WHEN 'credit_note' THEN -i.total_minor ELSE i.total_minor END), 0)::bigint
             FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE i.club_id = $1::uuid AND a.person_id = $2::uuid";
        Ok(sqlx::query_scalar(sql).bind(club).bind(&self.told[n].person).fetch_one(&self.pool).await?)
    }

    /// No bill of a club goes to an account that somebody has at another club.
    pub async fn bills_stay_at_their_club(&self) -> Result<()> {
        let sql = "SELECT count(*) FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.club_id <> i.club_id";
        let astray: i64 = sqlx::query_scalar(sql).fetch_one(&self.pool).await?;
        ensure!(astray == 0, "{astray} bills are from one club and stand on an account of another");
        Ok(())
    }
}
