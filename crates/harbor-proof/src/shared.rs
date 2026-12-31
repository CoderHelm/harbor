//! One membership that several pay for. A fixed amount is agreed for a month, so whoever pays it pays it once, however many bills
//! the month comes in, and whoever pays the rest pays all that is left.

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use serde_json::json;

use crate::plain;
use crate::world::{FINANCE, World};

impl World {
    async fn membership_of(&self, n: usize) -> Result<String> {
        let sql = "SELECT id::text FROM memberships.membership WHERE account_id = $1::uuid";
        Ok(sqlx::query_scalar(sql).bind(self.account(n)).fetch_one(&self.pool).await?)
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
