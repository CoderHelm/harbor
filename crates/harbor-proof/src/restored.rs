//! A database that takes the place of a newer one. It does not know whom Harbor charged since the copy was made, and the
//! provider does. Nothing that Harbor starts by itself may take money from then on, until a person has looked.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::bank::{Back, State};
use crate::by_itself::{APRIL, LISTS};
use crate::page::Habits;
use crate::person::Press;
use crate::world::{FINANCE, Member, PRICE, Reply, World, causes_between, list, string};

/// Words that stand in every alarm and text about it.
const SAID: &str = "put back to an earlier state";
/// Where a person reads about it, with the list of what was asked for since.
const PAGE: &str = "/v1/billing/put-back";

/// The files that lie beside a database that was put back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Beside {
    /// They know what happened since the copy.
    SinceThen,
    /// They were copied and put back together with the database.
    AsOld,
    /// Harbor was installed anew, so there are none.
    New,
}

impl World {
    /// Harbor billed April by itself, and a copy from the day before is there.
    pub async fn with_april_since_the_copy(members: usize) -> Result<Self> {
        Self::that_bills_by_itself(members).await?.takes_april_since_the_copy(members).await
    }

    /// The same where the provider can list what it took.
    pub async fn with_april_since_the_copy_at_stripe(members: usize) -> Result<Self> {
        let w = World::open_with_stripe(vec![Member::card(); members]).await?;
        w.bills_by_itself_from_now().await?.takes_april_since_the_copy(members).await
    }

    async fn takes_april_since_the_copy(self, members: usize) -> Result<Self> {
        let mut w = self;
        w.until_the_last_of_march().await?;
        w.is_copied().await?;
        w.is_after_the_hour_by(1).await?;
        w.is_billed_by_itself(APRIL).await?;
        ensure!(w.times_taken().await? == 2 * members, "March and April were to be paid by all, so this story shows nothing");
        w.it_is_said(12)?;
        Ok(w)
    }

    /// Harbor has to say what happened, at least once and no more often than this.
    pub fn it_is_said(&mut self, most: usize) -> Result<()> {
        self.grumbles =
            if self.begins_by_itself { &[SAID, "harbor::billing::by_itself", "harbor::watch", LISTS] } else { &[SAID, "work that should be done is not"] };
        causes_between(SAID, 1, most)?;
        // Each night says once more what waits for a person, and after a day that a month is not billed.
        causes_between("work that should be done is not", 0, most)?;
        causes_between("The day of this month has passed", 0, 2)
    }

    async fn page_about_it(&self) -> Result<Option<Value>> {
        let said = self.send(FINANCE, "GET", PAGE, &[], None).await?;
        ensure!(matches!(said.status, 200 | 404), "{} was answered {}: {}", said.to, said.status, said.body);
        Ok(Some(said.body["put_back"].clone()).filter(|p| said.status == 200 && !p.is_null()))
    }

    /// Somebody who opens Harbor reads that the database is an older one.
    pub async fn a_person_is_told(&self) -> Result<()> {
        if self.page_about_it().await?.is_some() {
            return Ok(());
        }
        let now = self.about_by_itself().await?;
        let why = string(&now, "/paused_why");
        ensure!(!now["paused_at"].is_null() && why.contains(SAID), "the database was put back, and nobody is told: {now}");
        Ok(())
    }

    /// Everything nobody knows the end of, page after page. Each stands there once.
    pub async fn nobody_knows_about_these(&self) -> Result<Vec<Value>> {
        let (mut all, mut after) = (Vec::<Value>::new(), None::<String>);
        for _ in 0..100 {
            let path = format!("{PAGE}/payments{}", after.map(|a| format!("?after={a}")).unwrap_or_default());
            let said = self.send(FINANCE, "GET", &path, &[], None).await?;
            ensure!(
                said.status == 200,
                "Harbor shows no list of what was asked for since the copy, so a person can compare nothing: {} {}",
                said.status,
                said.body
            );
            all.extend(list(&said.body["payments"]).iter().cloned());
            after = said.body["next"].as_str().map(String::from);
            if after.is_none() {
                let ids: BTreeSet<_> = all.iter().map(|p| string(p, "/id")).collect();
                ensure!(ids.len() == all.len(), "{} lines name {} payments", all.len(), ids.len());
                return Ok(all);
            }
        }
        bail!("the list has no end")
    }

    /// Waits until Harbor has read what it can find out by itself, and gives the page then.
    pub async fn harbor_has_read_all(&self) -> Result<Value> {
        for _ in 0..8 {
            let page = self.page_about_it().await?.context("nobody is told that the database was put back")?;
            ensure!(page["complete"].is_boolean(), "the page does not say whether its list is complete: {page}");
            if page["complete"] == true {
                return Ok(page);
            }
            self.regular_work().await?;
        }
        bail!("Harbor does not come to the end of its list: {:?}", self.page_about_it().await?)
    }

    /// The list names April of each of these members once, and nobody else.
    pub async fn the_list_names(&self, members: &[usize]) -> Result<()> {
        let page = self.harbor_has_read_all().await?;
        let listed = self.nobody_knows_about_these().await?;
        let named = |n: usize| listed.iter().filter(|a| a["payer"] == self.account(n) && a["amount_minor"] == PRICE).count();
        let wrong: Vec<_> = (0..self.told.len()).filter(|n| named(*n) != usize::from(members.contains(n))).collect();
        ensure!(wrong.is_empty() && listed.len() == members.len(), "the list is wrong about {wrong:?}, and has {} lines for {}", listed.len(), members.len());
        ensure!(list(&page["asked"]).len() == listed.len().min(100), "the page shows {} of {}", list(&page["asked"]).len(), listed.len());
        Ok(())
    }

    /// A person looks each of them up in the provider's own records, and says what stands there. A refund comes after its payment.
    pub async fn a_person_answers_for_all(&self) -> Result<()> {
        let book = self.book().await?;
        let (back, paid): (Vec<_>, Vec<_>) = self.nobody_knows_about_these().await?.into_iter().partition(|one| one["refund_of"].is_string());
        for one in paid.iter().chain(&back) {
            let id = string(one, "/id");
            let there = if one["refund_of"].is_string() {
                book.refunds.iter().find(|r| r.reference == id && r.state == Back::Given).map(|r| ("given_back", &r.psp))
            } else {
                book.charges.iter().find(|c| c.reference == id && c.state == State::Taken).map(|c| ("paid", &c.psp))
            };
            let path = format!("{PAGE}/payments/{id}");
            let mut what = match there {
                Some((answer, psp)) => json!({ "answer": answer, "provider_ref": psp, "reason": "It is in the provider's records" }),
                None => {
                    json!({ "answer": if one["refund_of"].is_string() { "not_given" } else { "not_taken" }, "reason": "It is not in the provider's records" })
                }
            };
            if one["ask_bill"] == true {
                what["owes_less"] = true.into();
            }
            if there.is_none() {
                let first = self.at_the_desk(&path, what.clone()).await?;
                ensure!(first.status == 422, "nobody said that they looked, and Harbor believes it: {} {}", first.status, first.body);
                what["looked_up"] = true.into();
            }
            self.at_the_desk(&path, what).await?.done()?;
        }
        let left = self.nobody_knows_about_these().await?;
        ensure!(left.is_empty(), "all were answered, and these are still there: {left:?}");
        Ok(())
    }

    /// Everybody paid this many months, once each, and Harbor knows it.
    pub async fn all_paid_once(&self, months: usize) -> Result<()> {
        for n in 0..self.told.len() {
            let taken = self.times_taken_from(n).await?;
            ensure!(taken == months, "{} paid {taken} times for {months} months", self.told[n].name);
            let known = self.payments(n).await?.iter().filter(|p| p["state"] == "paid").count();
            ensure!(
                known == months && self.owes(n).await? == 0,
                "{} paid {months} times, and Harbor has {known} and says they owe {}",
                self.told[n].name,
                self.owes(n).await?
            );
        }
        Ok(())
    }

    /// No stop is left that somebody has to end.
    pub async fn nobody_has_to_look_any_more(&self) -> Result<()> {
        let (page, now) = (self.page_about_it().await?, self.about_by_itself().await?);
        ensure!(page.is_none() && now["paused_at"].is_null(), "a person let it go on once, and there is another stop: {page:?} {now}");
        Ok(())
    }

    /// A payer is told no, and is told nothing of what happened to the database.
    fn says_no_and_not_why(said: &Reply) -> Result<()> {
        let refused = said.status == 409 || said.status == 200 && !matches!(string(&said.body, "/state").as_str(), "asked" | "ready");
        ensure!(refused && said.body.get("url").is_none_or(Value::is_null), "the payer was not refused: {} {}", said.status, said.body);
        let text = said.body.to_string().to_lowercase();
        let named: Vec<_> = ["database", "put back", "restore", "backup", "copy", "earlier state"].into_iter().filter(|w| text.contains(w)).collect();
        ensure!(named.is_empty(), "the payer reads {named:?}: {text}");
        Ok(())
    }

    /// The payer presses the button behind a link they have. There is no page to pay on for them.
    pub async fn the_payer_gets_no_page(&self, secret: &str) -> Result<()> {
        let before = self.book().await?.pages.len();
        let mut said = self.payer_sends("open", json!({ "secret": secret })).await?;
        self.quiet().await?;
        for _ in 0..50 {
            if said.status != 200 || said.body["state"] != "asked" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            said = self.payer_sends("read", json!({ "secret": secret })).await?;
        }
        ensure!(self.book().await?.pages.len() == before, "nobody has looked yet, and a new page to pay on was made: {}", said.body);
        Self::says_no_and_not_why(&said)
    }

    /// What a member paid on a page is in Harbor's book once, and nothing is owed any more.
    pub async fn the_page_is_booked_once(&self, n: usize) -> Result<()> {
        let all = self.payments(n).await?;
        let paid: Vec<_> = all.iter().filter(|p| p["state"] == "paid").collect();
        ensure!(paid.len() == 1 && paid[0]["amount_minor"] == PRICE, "{PRICE} came on a page once, and Harbor has {paid:?}");
        ensure!(self.owes(n).await? == 0, "it was paid on a page, and {} is still owed", self.owes(n).await?);
        // Whoever pays on a page is unknown to the provider, which has only the number that Harbor gave.
        let (id, book) = (string(paid[0], "/id"), self.book().await?);
        let there = book.charges.iter().filter(|c| c.reference == id && c.state == State::Taken).count();
        ensure!(there == 1, "Harbor has this payment from a page once, and the provider {there} times");
        Ok(())
    }

    /// Somebody has looked, and lets Harbor go on.
    pub async fn a_person_lets_it_go_on(&self) -> Result<()> {
        let page = self.page_about_it().await?;
        if let Some(page) = &page {
            let path = format!("{PAGE}/{}/go-on", string(page, "/id"));
            let mut said = self.at_the_desk(&path, json!({})).await?;
            // Harbor may still be reading what was paid since the copy.
            for _ in 0..8 {
                if said.status != 409 {
                    break;
                }
                self.regular_work().await?;
                said = self.at_the_desk(&path, json!({})).await?;
            }
            // What Harbor cannot find out by itself is asked for, one thing after the other.
            let mut looked = json!({});
            for _ in 0..2 {
                match said.body["field"].as_str() {
                    Some("compared") if said.status == 422 => looked["compared"] = true.into(),
                    Some("disputes") if said.status == 422 => looked["disputes"] = self.accounts_without_a_list().await?.into(),
                    _ => break,
                }
                said = self.at_the_desk(&path, looked.clone()).await?;
            }
            said.done()?;
        }
        if !self.about_by_itself().await?["paused_at"].is_null() {
            return self.goes_on_by_itself().await;
        }
        ensure!(page.is_some(), "nobody was told, so there is nothing a person could let go on");
        Ok(())
    }

    /// What every payer was asked for so far, whatever became of it.
    pub async fn asked_so_far(&self) -> Result<BTreeMap<String, Vec<(i64, State)>>> {
        let mut all: BTreeMap<String, Vec<_>> = BTreeMap::new();
        for c in self.book().await?.charges {
            all.entry(c.shopper).or_default().push((c.amount, c.state));
        }
        Ok(all)
    }

    /// Nobody was asked for anything more than this.
    pub async fn nobody_was_asked_since(&self, before: &BTreeMap<String, Vec<(i64, State)>>, when: &str) -> Result<()> {
        let now = self.asked_so_far().await?;
        let more: Vec<_> = now.iter().filter(|(who, asked)| before.get(*who) != Some(asked)).map(|(who, asked)| (who, before.get(who), asked)).collect();
        ensure!(more.is_empty(), "nobody has looked yet, and {when} Harbor asked {} payers again: {more:?}", more.len());
        Ok(())
    }

    /// An hour and then some nights go by, and nobody presses anything. Harbor asks no payer for money.
    pub async fn harbor_charges_nobody(&mut self, nights: u32) -> Result<()> {
        let before = self.asked_so_far().await?;
        if self.begins_by_itself {
            for _ in 0..2 {
                self.regular_work().await?;
            }
            self.nobody_was_asked_since(&before, "in the first minutes").await?;
        }
        self.an_hour_goes_by().await?;
        self.nobody_was_asked_since(&before, "in the first hour").await?;
        for night in 1..=nights {
            self.days(1).await?;
            self.nobody_was_asked_since(&before, &format!("in night {night}")).await?;
        }
        Ok(())
    }

    /// Somebody who knows nothing of it bills this month. Harbor may refuse that, or begin and pause.
    pub async fn somebody_bills_the_month(&self) -> Result<()> {
        let made = self.post("/v1/billing/runs", json!({ "club_id": self.club, "month": self.today()? })).await?;
        if made.status == 409 {
            return Ok(());
        }
        let run = string(&made.done()?, "/id");
        self.run_in(&run, &["ready"]).await?;
        let said = self.presses_start(&run).await?;
        ensure!(said.status == 409 || (200..300).contains(&said.status), "{} was answered {}: {}", said.to, said.status, said.body);
        self.run_in(&run, if said.status == 409 { &["ready", "paused"] } else { &["done", "paused"] }).await?;
        self.quiet().await
    }

    /// Staff take money from a member themselves. They are warned once, nothing is taken by that, and when they say yes it goes through.
    /// Then the provider is asked so many times, which is never for cash.
    pub async fn staff_are_warned_and_go_on(&self, n: usize, press: &Press, asked: usize) -> Result<()> {
        let (before, who) = (self.asked_so_far().await?, self.sign_in().await?);
        let said = self.press(&who, press).await?;
        if (200..300).contains(&said.status) {
            bail!("the database was put back, and staff took money without a word about it with {}: {}", said.to, said.body);
        }
        let field = string(&said.body, "/field");
        let detail = string(&said.body, "/detail");
        ensure!(said.status == 422 && !field.is_empty(), "staff are refused and cannot say yes: {} {}", said.status, said.body);
        ensure!(detail.contains("earlier"), "staff are asked about something else: {detail}");
        self.nobody_was_asked_since(&before, "before staff said yes").await?;
        self.press(&who, &press.with_yes(&field)).await?.done()?;
        let now = self.asked_so_far().await?;
        let times = |all: &BTreeMap<String, Vec<_>>| all.get(&self.shopper(n)).map_or(0, Vec::len);
        ensure!(times(&now) == times(&before) + asked, "staff said yes, and the provider was asked {} times more", times(&now) - times(&before));
        Ok(())
    }

    /// Staff make a link to pay, and the payer opens it at once. Harbor may warn staff before, and there is no page in any case.
    pub async fn a_new_link_gives_no_page(&mut self, n: usize) -> Result<()> {
        let made = self.asks_for_link(n, "card", Habits::default()).await?;
        if !(200..300).contains(&made.status) {
            ensure!(matches!(made.status, 409 | 422), "{} was answered {}: {}", made.to, made.status, made.body);
            return Ok(());
        }
        let secret = string(&made.body, "/url").split_once('#').context("the link has no secret")?.1.to_string();
        self.the_payer_gets_no_page(&secret).await
    }

    /// Somebody at the desk asks to give this much of a payment back.
    pub async fn wants_to_give_back(&self, payment: &str, amount: i64, yes: Option<&str>) -> Result<Reply> {
        let mut what = json!({ "reason": "Asked at the desk", "owes_less": true, "amount_minor": amount });
        if let Some(field) = yes {
            what[field] = true.into();
        }
        self.at_the_desk(&format!("/v1/payments/{payment}/refunds"), what).await
    }

    /// What the provider gave back or is about to, as it stands in its own book.
    pub async fn went_back(&self) -> Result<Vec<i64>> {
        Ok(self.book().await?.refunds.iter().filter(|r| matches!(r.state, Back::Asked | Back::Given)).map(|r| r.amount).collect())
    }

    /// They read that an earlier refund may be missing, and nothing leaves by that. Gives the field with which they say yes.
    pub async fn is_warned_before_a_refund(&self, payment: &str, amount: i64) -> Result<String> {
        let before = self.went_back().await?;
        let said = self.wants_to_give_back(payment, amount, None).await?;
        let now = self.went_back().await?;
        ensure!(now == before, "GIVEN BACK without a word about the restore: {before:?} became {now:?}");
        let field = string(&said.body, "/field");
        ensure!(said.status == 422 && !field.is_empty() && field != "amount_minor", "nobody is asked whether they are sure: {} {}", said.status, said.body);
        Ok(field)
    }

    /// Harbor has a refund of this payment once, or its list says that nobody knows what became of it. Gives whether it has it.
    pub async fn the_refund_is_known_or_named(&self, payment: &str, refund: &str, amount: i64) -> Result<bool> {
        let said = self.get(&format!("/v1/payments/{payment}")).await?;
        let there: Vec<_> = list(&said["refunds"]).iter().map(|r| (string(r, "/id"), r["amount_minor"].as_i64(), string(r, "/state"))).collect();
        ensure!(there.len() < 2, "one refund was made, and Harbor has {there:?}");
        if let [(_, minor, _)] = there.as_slice() {
            ensure!(*minor == Some(amount), "{amount} went back, and Harbor has {there:?}");
            return Ok(true);
        }
        let named = self.nobody_knows_about_these().await?.iter().any(|one| one.to_string().contains(refund));
        ensure!(named, "{amount} of a payment went back, and Harbor shows it nowhere: {said}");
        Ok(false)
    }

    /// Nobody can let Harbor go on, and it says why.
    pub async fn nobody_can_let_it_go_on(&self) -> Result<()> {
        let page = self.page_about_it().await?.context("nobody is told that the database was put back")?;
        let path = format!("{PAGE}/{}/go-on", string(&page, "/id"));
        for _ in 0..3 {
            let said = self.at_the_desk(&path, json!({ "compared": true, "disputes": self.accounts_without_a_list().await? })).await?;
            ensure!(said.status == 409, "a list could not be read, and somebody let Harbor go on: {} {}", said.status, said.body);
            self.regular_work().await?;
        }
        Ok(())
    }

    /// The accounts at a provider that cannot say which disputes came since the copy.
    async fn accounts_without_a_list(&self) -> Result<Vec<Value>> {
        let page = self.page_about_it().await?.context("nobody is told that the database was put back")?;
        Ok(list(&page["disputes"]).iter().map(|a| a["id"].clone()).collect())
    }

    /// Nobody lets Harbor go on before they said that they looked for disputes at the provider of this club.
    pub async fn somebody_has_to_look_for_disputes(&self) -> Result<()> {
        let page = self.harbor_has_read_all().await?;
        let there = self.accounts_without_a_list().await?;
        ensure!(there == [json!(self.provider_account)], "the club has one account whose disputes nobody can list, and the page names {there:?}");
        for looked in [json!({ "compared": true }), json!({ "compared": true, "disputes": [] }), json!({ "compared": true, "disputes": [uuid::Uuid::nil()] })] {
            let said = self.at_the_desk(&format!("{PAGE}/{}/go-on", string(&page, "/id")), looked.clone()).await?;
            ensure!(
                said.status == 422 && said.body["field"] == "disputes",
                "nobody looked for disputes, and {looked} was answered {}: {}",
                said.status,
                said.body
            );
        }
        ensure!(self.page_about_it().await?.is_some(), "every press was refused, and Harbor goes on");
        Ok(())
    }

    /// The desk may take checks, and use the credit of a member.
    pub async fn the_desk_takes_checks(&self) -> Result<()> {
        let ways = json!({ "club_id": self.club, "methods": ["check", "credit"] });
        self.send(FINANCE, "PUT", "/v1/desk/pay-methods", &[Self::fresh_key()], Some(ways)).await?.done().map(drop)
    }

    /// A member pays by check at the desk, toward what they owe.
    pub fn press_check_at_the_desk(&self, n: usize, amount: i64) -> Press {
        let paid = json!([{ "method": "check", "amount_minor": amount, "reference": "1042" }]);
        Press::new("/v1/desk/payments".into(), json!({ "club_id": self.club, "person_id": self.told[n].person, "payments": paid, "owed_minor": amount }))
    }

    /// A towel is sold at the desk, paid by check or with the credit of a member. Gives the sale.
    pub async fn sells_a_towel(&self, amount: i64, with_credit_of: Option<usize>) -> Result<Value> {
        self.the_desk_takes_checks().await?;
        let towel = json!({ "club_id": self.club, "name": "Towel", "barcodes": [], "price_minor": amount, "tax_rate": 0, "counted": false });
        let towel = self.at_the_desk("/v1/stock", towel).await?.done()?;
        let person = with_credit_of.map(|n| self.told[n].person.as_str());
        let mut sale = json!({
            "club_id": self.club, "person_id": person, "lines": [{ "item_id": towel["id"], "quantity": 1, "unit_minor": amount }],
            "payments": [{ "method": "check", "amount_minor": amount, "reference": "1042" }],
        });
        if person.is_some() {
            sale["payments"] = json!([{ "method": "credit", "amount_minor": amount, "payer_id": person }]);
        }
        self.at_the_desk("/v1/desk/sales", sale).await?.done()
    }

    /// Somebody brings it back, and wants the money.
    pub async fn takes_the_towel_back(&self, sale: &Value, credit_of: Option<usize>, yes: Option<&str>) -> Result<Reply> {
        let amount = &sale["lines"][0]["unit_minor"];
        let mut what = json!({
            "reason": "Torn", "lines": [{ "line_id": sale["lines"][0]["id"], "quantity": 1, "to_shelf": false }],
            "payments": [{ "method": "check", "amount_minor": amount, "reference": "1043" }],
        });
        if let Some(field) = yes {
            what[field] = true.into();
        }
        if let Some(n) = credit_of {
            what["payments"] = json!([{ "method": "credit", "amount_minor": amount, "payer_id": self.told[n].person }]);
        }
        self.at_the_desk(&format!("/v1/desk/sales/{}/returns", string(sale, "/id")), what).await
    }
}
