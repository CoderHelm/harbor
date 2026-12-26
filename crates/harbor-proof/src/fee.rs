//! Somebody gives their place back too late, or does not come, and the club lets the fee for it go afterwards.

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::world::{Reply, World, list, number, string};

pub const FEE: i64 = 1_500;

impl World {
    /// They book a class of this evening and then do not come, or cancel when it costs already. The next bill has the fee.
    pub async fn owes_a_fee(&mut self, n: usize, missed: bool) -> Result<String> {
        let rule = json!({ "name": "Classes", "who": "members", "opens_days": 7, "closes_minutes": 0, "cancel_minutes": 1_440, "waitlist_cutoff_minutes": 0,
            "late_cancel": "fee", "no_show": "fee", "fee_minor": FEE });
        let rule = self.at_the_desk("/v1/booking-rules", rule).await?.done()?;
        let group = self.at_the_desk("/v1/activity-groups", json!({ "name": "Classes" })).await?.done()?;
        let class = json!({ "group_id": group["id"], "kind": "class", "name": "Spin", "minutes": 45, "capacity": 12, "rule_id": rule["id"] });
        let class = self.at_the_desk("/v1/activities", class).await?.done()?;
        let (starts,): (String,) = sqlx::query_as("SELECT to_char(($1 + interval '2 hours') AT TIME ZONE 'America/New_York', 'YYYY-MM-DD\"T\"HH24:MI')")
            .bind(self.clock.now()?)
            .fetch_one(&self.pool)
            .await?;
        let session = json!({ "activity_id": class["id"], "club_id": self.club, "starts_local": starts, "publish": true });
        let session = string(&self.at_the_desk("/v1/schedule/sessions", session).await?.done()?, "/id");
        let booking = json!({ "session_id": session, "person_id": self.told[n].person });
        let booking = string(&self.at_the_desk("/v1/bookings", booking).await?.done()?, "/id");
        if missed {
            self.minutes(180)?;
            let marks = json!({ "marks": [{ "booking_id": booking, "state": "no_show" }] });
            self.at_the_desk(&format!("/v1/schedule/sessions/{session}/attendance"), marks).await?.done()?;
        } else {
            self.at_the_desk(&format!("/v1/bookings/{booking}/cancel"), json!({})).await?.done()?;
        }
        let (penalty, fee): (Option<String>, Option<i64>) =
            sqlx::query_as("SELECT penalty, fee_minor FROM bookings.booking WHERE id = $1::uuid").bind(&booking).fetch_one(&self.pool).await?;
        ensure!(penalty.as_deref() == Some("fee") && fee == Some(FEE), "it was to cost them {FEE}, and the booking says {penalty:?} {fee:?}");
        self.told[n].owed_besides += FEE;
        Ok(booking)
    }

    /// Staff press to let it go, whatever Harbor answers.
    pub async fn lets_the_fee_go(&self, booking: &str) -> Result<Reply> {
        self.at_the_desk(&format!("/v1/bookings/{booking}/waive-fee"), json!({ "reason": "The class had moved" })).await
    }

    /// It is let go and off the bill. `given_up_before` is the part of it that the club had written off already.
    pub async fn the_fee_is_off(&mut self, n: usize, booking: &str, given_up_before: i64) -> Result<()> {
        let said = self.lets_the_fee_go(booking).await?.done()?;
        ensure!(said["credit_note_id"].is_string() && said["waits"].is_null(), "nothing stands in the way, and staff read {said}");
        self.told[n].forgiven += FEE - given_up_before;
        ensure!(self.fee_to_give_back(n, booking).await?.is_none(), "the fee is off the bill, and is listed as one to give back");
        Ok(())
    }

    /// What the payer's page says about a fee that is let go and still on the bill.
    pub async fn fee_to_give_back(&self, n: usize, booking: &str) -> Result<Option<Value>> {
        let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
        let fees = account["booking_fees"].as_array().context("the page of the payer lists no fees at all")?;
        Ok(fees.iter().find(|f| f["booking_id"] == booking && f["reason"] == "give_back").cloned())
    }

    /// The same in the list somebody works through after a run.
    pub async fn is_in_the_check(&self, run: &str, booking: &str) -> Result<bool> {
        let check = self.get(&format!("/v1/billing/runs/{run}/check")).await?;
        Ok(list(&check["booking_fees"]).iter().any(|f| f["booking_id"] == booking && f["reason"] == "give_back" && number(f, "/amount_minor") == FEE))
    }
}
