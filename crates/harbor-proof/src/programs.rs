//! Places in a program that has a price, and what becomes of the money when one ends.

use std::pin::pin;

use anyhow::{Context, Result, bail, ensure};
use chrono::{Days, NaiveDate};
use serde_json::{Value, json};

use crate::bank::Back;
use crate::world::{FINANCE, Reply, World, list, number, string};

/// A place that somebody was billed for.
pub struct Place {
    pub n: usize,
    pub enrolment: String,
    pub bill: String,
    pub price: i64,
}

impl World {
    /// A program that begins in some days and has room for this many.
    pub async fn a_program(&self, price: i64, room: usize) -> Result<String> {
        let group = self.at_the_desk("/v1/activity-groups", json!({ "name": "Water" })).await?.done()?;
        let class = json!({ "group_id": group["id"], "kind": "class", "name": "Learn to Sail", "minutes": 60, "capacity": 12 });
        let class = self.at_the_desk("/v1/activities", class).await?.done()?;
        let begins = self.today()? + Days::new(5);
        let ends = begins + Days::new(90);
        let season = json!({ "club_id": self.club, "kind": "term", "name": "Spring", "starts_on": begins, "ends_on": ends, "state": "published" });
        let season = self.at_the_desk("/v1/seasons", season).await?.done()?;
        let program = json!({ "season_id": season["id"], "activity_id": class["id"], "name": "Junior Sailing", "capacity": room, "waitlist_size": 3, "state": "published" });
        let program = string(&self.at_the_desk("/v1/programs", program).await?.done()?, "/id");
        self.costs(&program, price).await?;
        Ok(program)
    }

    /// The program gets a week of its own with room for this many, and gives its number and its days.
    pub async fn has_a_week(&self, program: &str, name: &str, begins_in: u64, room: usize) -> Result<(String, NaiveDate, NaiveDate)> {
        let first = self.today()? + Days::new(begins_in);
        let last = first + Days::new(6);
        let week = json!({ "name": name, "starts_on": first, "ends_on": last, "capacity": room });
        let id = self.has_a_part(program, week).await?;
        Ok((id, first, last))
    }

    pub async fn has_a_part(&self, program: &str, part: Value) -> Result<String> {
        let name = string(&part, "/name");
        self.at_the_desk(&format!("/v1/programs/{program}/parts"), part).await?.done()?;
        let sql = "SELECT id::text FROM bookings.offering_part WHERE offering_id = $1::uuid AND name = $2";
        Ok(sqlx::query_scalar(sql).bind(program).bind(name).fetch_one(&self.pool).await?)
    }

    /// The same as `would_enroll` for some weeks, where staff say why they do it although it has begun.
    pub async fn would_enroll_late(&self, program: &str, n: usize, weeks: &[&str]) -> Result<Value> {
        let mut what = self.would_enroll(program, n).await?;
        what["part_ids"] = json!(weeks);
        what["reason"] = "They were on the phone in time".into();
        Ok(what)
    }

    /// How many places, bills and tries to charge there are for a member. Someone who ended their place or waits has none.
    pub async fn has_of_a_program(&self, n: usize) -> Result<(i64, i64, i64, usize)> {
        let person = &self.told[n].person;
        let (enrolled, places): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM bookings.enrolment WHERE person_id = $1::uuid AND state = 'enrolled'), (SELECT count(*) FROM billing.place WHERE person_id = $1::uuid)",
        )
        .bind(person)
        .fetch_one(&self.pool)
        .await?;
        Ok((enrolled, places, self.bills_of(n).await?, self.times_asked(n).await?))
    }

    /// The days that the bill of a place is for.
    pub async fn days_of(&self, place: &Place) -> Result<(NaiveDate, NaiveDate)> {
        let sql = "SELECT period_start, period_end FROM billing.invoice_line WHERE invoice_id = $1::uuid";
        let lines: Vec<(NaiveDate, NaiveDate)> = sqlx::query_as(sql).bind(&place.bill).fetch_all(&self.pool).await?;
        let [days] = lines.as_slice() else { anyhow::bail!("a place is one line of a bill, and this one has {lines:?}") };
        Ok(*days)
    }

    pub async fn costs(&self, program: &str, price: i64) -> Result<()> {
        let version = number(&self.get(&format!("/v1/programs/{program}")).await?, "/version");
        let what = json!({ "money": "here", "amount_minor": price });
        self.post_version(FINANCE, "PUT", &format!("/v1/programs/{program}/price"), version, what).await?.done().map(drop)
    }

    /// The same with a tax that comes on top. Gives what a place comes to.
    pub async fn costs_with_a_tax(&self, program: &str, price: i64, millionths: i64) -> Result<i64> {
        let path = format!("/v1/clubs/{}/billing", self.club);
        self.at_the_desk(&path, json!({ "tax_category": { "code": "lessons", "name": "Lessons" } })).await?.done()?;
        let rate = json!({ "tax_rate": { "category": "lessons", "name": "State", "rate_ppm": millionths, "starts_on": "2031-01-01" } });
        self.at_the_desk(&path, rate).await?.done()?;
        let version = number(&self.get(&format!("/v1/programs/{program}")).await?, "/version");
        let what = json!({ "money": "here", "amount_minor": price, "tax_category": "lessons" });
        self.post_version(FINANCE, "PUT", &format!("/v1/programs/{program}/price"), version, what).await?.done()?;
        Ok(price + (price * millionths + 500_000) / 1_000_000)
    }

    /// A child of a member, who may pay for it. It has no card and no account.
    pub async fn a_child_of(&self, n: usize, name: &str) -> Result<String> {
        let child = json!({ "first_name": name, "last_name": "Moss", "birth_date": "2022-05-04", "home_club_id": self.club });
        let child = string(&self.at_the_desk("/v1/people", child).await?.done()?, "/id");
        self.may_pay_for(n, &child).await?;
        Ok(child)
    }

    async fn may_pay_for(&self, n: usize, child: &str) -> Result<()> {
        let tie = json!({ "from_person_id": self.told[n].person, "to_person_id": child, "kind": "guardian", "rights": ["book_for", "pay_for", "view"], "ends_on": null });
        self.at_the_desk("/v1/relationships", tie).await?.done().map(drop)
    }

    /// One member may pay for another, who has a card of their own.
    pub async fn may_pay_for_member(&self, n: usize, other: usize) -> Result<String> {
        let child = self.told[other].person.clone();
        self.may_pay_for(n, &child).await?;
        Ok(child)
    }

    /// Whether Harbor keeps an account for somebody, so that money could go there.
    pub async fn has_an_account(&self, person: &str) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.account WHERE person_id = $1::uuid)").bind(person).fetch_one(&self.pool).await?)
    }

    /// What the page sends when a member pays for a place of their own at the price it showed.
    pub async fn would_enroll(&self, program: &str, n: usize) -> Result<Value> {
        self.would_pay_for(program, n, &self.told[n].person).await
    }

    /// The same for somebody else, for whom the member may pay.
    pub async fn would_pay_for(&self, program: &str, n: usize, person: &str) -> Result<Value> {
        let payer = &self.told[n].person;
        let quote = self.quoted(program, person, &format!("&payer_id={payer}")).await?;
        Ok(json!({ "person_id": person, "payer_id": payer, "seen": quote["seen"], "agreed": true }))
    }

    async fn quoted(&self, program: &str, person: &str, also: &str) -> Result<Value> {
        self.send(FINANCE, "GET", &format!("/v1/programs/{program}/quote?person_id={person}{also}"), &[], None).await?.done()
    }

    /// Whom the page proposes as the payer when nobody has chosen one.
    pub async fn is_proposed_to_pay_for(&self, program: &str, n: usize, person: &str) -> Result<bool> {
        Ok(string(&self.quoted(program, person, "").await?, "/payer_id") == self.told[n].person)
    }

    pub async fn enrolls(&self, program: &str, key: &str, what: &Value) -> Result<Reply> {
        let said = self.send(FINANCE, "POST", &format!("/v1/programs/{program}/enrolments"), &[("idempotency-key", key.into())], Some(what.clone())).await?;
        self.quiet().await?;
        Ok(said)
    }

    /// Writes down that a member agreed to pay for a place, and what Harbor made of it.
    pub fn has_a_place(&mut self, n: usize, price: i64, said: &Value) -> Result<Place> {
        let bill = string(said, "/place/invoice_id");
        ensure!(
            said["state"] == "enrolled" && !bill.is_empty() && said["place"]["total_minor"] == price,
            "a place for {price} was sold, and Harbor says {said}"
        );
        self.told[n].owed_besides += price;
        Ok(Place { n, enrolment: string(said, "/id"), bill, price })
    }

    pub async fn gets_a_place(&mut self, program: &str, n: usize, price: i64) -> Result<Place> {
        let what = self.would_enroll(program, n).await?;
        let said = self.enrolls(program, &Self::fresh_key().1, &what).await?.done()?;
        self.has_a_place(n, price, &said)
    }

    /// A member pays for the place of somebody else, and the bill is theirs.
    pub async fn pays_for_a_place(&mut self, program: &str, n: usize, person: &str, price: i64) -> Result<Place> {
        let what = self.would_pay_for(program, n, person).await?;
        let said = self.enrolls(program, &Self::fresh_key().1, &what).await?.done()?;
        let place = self.has_a_place(n, price, &said)?;
        self.is_billed_to(&place, person).await?;
        Ok(place)
    }

    pub async fn is_billed_to(&self, place: &Place, person: &str) -> Result<()> {
        let bill = self.get(&format!("/v1/invoices/{}", place.bill)).await?;
        ensure!(bill["account_id"] == self.account(place.n), "BILLED TO SOMEBODY ELSE: the parent pays for this place, and the bill is {bill}");
        ensure!(bill["lines"][0]["person_id"] == person, "the bill does not say for whom the place is: {}", bill["lines"]);
        Ok(())
    }

    pub async fn ends_the_place(&self, place: &Place) -> Result<()> {
        let said = self.at_the_desk(&format!("/v1/enrolments/{}/cancel", place.enrolment), json!({ "reason": "They moved away" })).await?.done()?;
        ensure!(said["state"] == "cancelled", "the place did not end: {said}");
        self.is_undecided(place).await
    }

    pub async fn calls_off(&self, program: &str) -> Result<()> {
        let path = format!("/v1/programs/{program}");
        let mut what = self.get(&path).await?;
        let version = number(&what, "/version");
        (what["state"], what["reason"]) = ("cancelled".into(), "The boats are being repaired".into());
        self.post_version(FINANCE, "PUT", &path, version, what).await?.done()?;
        self.quiet().await
    }

    /// The bills of a payer on the list of those whose place has ended while nobody decided about the money.
    pub(crate) async fn undecided_bills(&self, n: usize) -> Result<Vec<String>> {
        let page = self.send(0, "GET", "/v1/invoices/page?where=undecided:is:yes&limit=200", &[], None).await?;
        // A program that sells no places has no such list.
        if (400..500).contains(&page.status) {
            return Ok(Vec::new());
        }
        let page = page.done()?;
        Ok(list(&page["rows"]).iter().filter(|r| r["account_id"] == self.account(n)).map(|r| string(r, "/id")).collect())
    }

    pub async fn is_undecided(&self, place: &Place) -> Result<()> {
        let bill = self.get(&format!("/v1/invoices/{}", place.bill)).await?;
        ensure!(bill["place"]["waits_since"].is_string(), "the place has ended, and its bill does not say that somebody has to decide: {}", bill["place"]);
        ensure!(self.undecided_bills(place.n).await?.contains(&place.bill), "the place has ended, and nobody finds its bill on a list");
        Ok(())
    }

    /// Asks to keep the bill as it is.
    pub async fn wants_to_keep(&self, place: &Place) -> Result<Reply> {
        self.at_the_desk(&format!("/v1/invoices/{}/keep", place.bill), json!({})).await
    }

    pub async fn keeps_the_bill(&self, place: &Place) -> Result<()> {
        self.wants_to_keep(place).await?.done()?;
        ensure!(!self.undecided_bills(place.n).await?.contains(&place.bill), "somebody kept the bill, and it still waits for a decision");
        Ok(())
    }

    pub async fn wants_to_take_off(&mut self, place: &Place, amount: i64) -> Result<Reply> {
        let what = json!({ "amount_minor": amount, "reason": "They left early" });
        let said = self.at_the_desk(&format!("/v1/invoices/{}/credit", place.bill), what).await?;
        if said.status < 300 {
            self.told[place.n].owed_besides -= amount;
        }
        Ok(said)
    }

    /// Lets the bill be paid in parts, the first of them so many days from now.
    pub async fn is_paid_in_parts(&self, place: &Place, parts: &[(u64, i64)]) -> Result<()> {
        let today = self.today()?;
        let parts: Vec<Value> = parts.iter().map(|(days, minor)| json!({ "due_on": today + Days::new(*days), "amount_minor": minor })).collect();
        self.at_the_desk(&format!("/v1/invoices/{}/installments", place.bill), json!({ "parts": parts })).await?.done().map(drop)
    }

    /// All that was given back to the card of a member, by the provider's own book.
    pub async fn went_back_to(&self, n: usize) -> Result<i64> {
        let (shopper, book) = (self.shopper(n), self.book().await?);
        let theirs = |payment: &str| book.charges.iter().any(|c| c.psp == payment && c.shopper == shopper);
        Ok(book.refunds.iter().filter(|r| r.state == Back::Given && theirs(&r.payment)).map(|r| r.amount).sum())
    }

    /// How often the provider was asked for money of a member, whatever became of it.
    pub async fn times_asked(&self, n: usize) -> Result<usize> {
        let shopper = self.shopper(n);
        Ok(self.book().await?.charges.iter().filter(|c| c.shopper == shopper).count())
    }

    /// Nights go by until Harbor charges a member by itself. The request stands at the provider's door while `meanwhile` happens,
    /// and is let in after that.
    pub async fn a_charge_leaves_in_the_night(&self, n: usize, most: u32, meanwhile: impl Future<Output = Result<()>>) -> Result<()> {
        self.charges_wait(n, true).await?;
        for _ in 0..most {
            self.minutes(24 * 60)?;
            self.database_follows().await?;
            let mut night = pin!(self.nightly());
            tokio::select! {
                done = &mut night => done?,
                there = self.until_one_stands_at_the_door(n) => {
                    there?;
                    let done = meanwhile.await;
                    self.charges_wait(n, false).await?;
                    night.await?;
                    done.context("while the charge was out")?;
                    self.quiet().await?;
                    return self.deliver().await.map(drop);
                }
            }
        }
        bail!("Harbor asked for nothing in {most} nights, so this story shows nothing")
    }
}
