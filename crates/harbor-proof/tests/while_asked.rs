//! A request to charge has left, and nobody can call it back. Until Harbor is through with asking, nobody can settle the
//! same bill another way, not even by saying that this is taken as well. It takes seconds, and then either the card paid
//! it, or the other way goes and nothing leaves any more.
//!
//! These wait for the change that refuses it.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::Next;
use harbor_proof::person::Press;
use harbor_proof::while_asked::{Instead, Other};
use harbor_proof::world::{Member, PRICE, World};
use serde_json::{Value, json};

const LOCKER: i64 = 5_000;
/// Somebody stands at the desk, so they hear within this long.
const ANSWERED_WITHIN: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ends {
    /// The provider takes the money.
    Taken,
    /// No request arrives, and nobody hears that.
    Lost,
}

/// A charge without an end, whose request stands at the provider's door, and the press that would settle its bill.
struct Out {
    w: World,
    press: Other,
    charge: String,
    /// How often the provider had taken money before.
    before: usize,
}

async fn a_request_is_out(instead: Instead, lost_before: usize) -> Result<Out> {
    let mut w = World::open(vec![Member::card()]).await?;
    let month = instead == Instead::WriteOff;
    if month {
        w.next(0, vec![Next::Refuse("12".into())]).await?;
    }
    w.bill().await?;
    w.deliver().await?;
    let (bill, amount) = if month { (w.bill_for(0).await?, PRICE) } else { (w.rents_a_locker(0, LOCKER).await?, LOCKER) };
    let press = w.prepares(0, instead, amount, &bill).await?;
    let before = w.times_taken().await?;
    w.next(0, vec![Next::LoseRequest; lost_before]).await?;
    w.charges_wait(0, true).await?;
    let charge = w.charge(0, amount, Some(&bill)).await?.done()?;
    let charge = charge["id"].as_str().context("the charge has no number")?.to_string();
    w.until_one_stands_at_the_door(0).await?;
    ensure!(w.times_taken().await? == before && w.is_open(&charge).await?, "the request did not wait, so this story shows nothing");
    Ok(Out { w, press, charge, before })
}

impl Out {
    /// All that a refused press must leave as it was.
    async fn stands(&self) -> Result<(Value, Vec<Value>, String)> {
        let account = self.w.get(&format!("/v1/billing/accounts/{}", self.w.account(0))).await?;
        Ok((account["owes_minor"].clone(), self.w.payments(0).await?.iter().map(|p| p["id"].clone()).collect(), format!("{:?}", self.w.stands(0).await?)))
    }

    async fn is_refused_meanwhile(&mut self) -> Result<()> {
        let before = self.stands().await?;
        for time in ["the first time", "again"] {
            let pressed = Instant::now();
            let said = self.w.settles(0, &self.press).await?;
            let what = self.press.instead;
            ensure!(said.status == 409, "the card is being asked at this moment, and {what:?} went through {time}: {} {}", said.status, said.body);
            ensure!(said.body["type"] == "being_asked", "{what:?} was refused for another reason: {}", said.body);
            ensure!(pressed.elapsed() < ANSWERED_WITHIN, "the desk heard after {:?}", pressed.elapsed());
        }
        let after = self.stands().await?;
        ensure!(before == after, "a refused press changed something: {before:?} became {after:?}");
        Ok(())
    }

    async fn ends(&mut self, how: Ends) -> Result<()> {
        self.w.charges_are_lost(0, how == Ends::Lost).await?;
        self.w.charges_wait(0, false).await?;
        self.w.until_asked_to_the_end(&self.charge).await?;
        self.w.deliver().await.map(drop)
    }

    async fn state(&self) -> Result<String> {
        Ok(self.w.get(&format!("/v1/payments/{}", self.charge)).await?["state"].as_str().unwrap_or_default().to_string())
    }

    /// The round is over, so the desk does not wait for minutes.
    async fn goes_through_now(&mut self) -> Result<Value> {
        let over = Instant::now();
        loop {
            let said = self.w.settles(0, &self.press).await?;
            if said.status < 300 {
                return Ok(said.body);
            }
            ensure!(said.status == 409 && said.body["type"] == "being_asked", "{:?} was answered {}: {}", self.press.instead, said.status, said.body);
            ensure!(over.elapsed() < ANSWERED_WITHIN, "nobody asks the card any more, and after {:?} it is still refused: {}", over.elapsed(), said.body);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

async fn it_is_settled_once(instead: Instead, lost_before: usize, ends: Ends) -> Result<()> {
    let mut x = a_request_is_out(instead, lost_before).await?;
    x.is_refused_meanwhile().await?;
    x.ends(ends).await?;
    if ends == Ends::Taken {
        ensure!(x.state().await? == "paid" && x.w.times_taken().await? == x.before + 1, "the card did not pay it once");
        if instead != Instead::CreditNote {
            let late = x.w.settles(0, &x.press).await?;
            ensure!(late.status == 409, "it was settled a second time after the card had paid it: {} {}", late.status, late.body);
        }
    } else {
        let said = x.goes_through_now().await?;
        ensure!(said["note"].is_null(), "nothing is asked for any more, and the desk is told that it is: {said}");
        x.w.charges_are_lost(0, false).await?;
        x.w.minutes(11)?;
        x.w.ask_again(&x.charge).await?;
        ensure!(
            matches!(x.state().await?.as_str(), "sent" | "unknown"),
            "the provider was asked, and Harbor says that it knows it was not paid: {}",
            x.state().await?
        );
        ensure!(x.w.times_taken().await? == x.before, "the card was charged for what was settled another way");
    }
    x.w.days(2).await?;
    ensure!(x.w.times_taken().await? == x.before + usize::from(ends == Ends::Taken), "something was taken on the days after");
    x.w.proven().await
}

#[tokio::test]
async fn no_cash_is_taken_while_the_card_is_asked_and_the_card_pays() -> Result<()> {
    it_is_settled_once(Instead::ByHand("cash"), 0, Ends::Taken).await
}

/// The last of the tries that Harbor makes by itself is out, after the desk had its answer.
#[tokio::test]
async fn no_cash_is_taken_while_the_card_is_asked_for_the_last_time() -> Result<()> {
    it_is_settled_once(Instead::ByHand("cash"), 2, Ends::Taken).await
}

#[tokio::test]
async fn cash_is_taken_once_nobody_asks_the_card_any_more() -> Result<()> {
    it_is_settled_once(Instead::ByHand("cash"), 0, Ends::Lost).await
}

#[tokio::test]
async fn no_check_and_no_wire_is_taken_while_the_card_is_asked() -> Result<()> {
    it_is_settled_once(Instead::ByHand("check"), 0, Ends::Lost).await?;
    it_is_settled_once(Instead::ByHand("wire"), 0, Ends::Taken).await
}

#[tokio::test]
async fn no_bill_is_taken_off_while_the_card_is_asked_and_the_card_pays() -> Result<()> {
    it_is_settled_once(Instead::CreditNote, 0, Ends::Taken).await
}

#[tokio::test]
async fn a_bill_is_taken_off_once_nobody_asks_the_card_any_more() -> Result<()> {
    it_is_settled_once(Instead::CreditNote, 0, Ends::Lost).await
}

#[tokio::test]
async fn nothing_is_written_off_while_the_card_is_asked_and_the_card_pays() -> Result<()> {
    it_is_settled_once(Instead::WriteOff, 0, Ends::Taken).await
}

#[tokio::test]
async fn a_debt_is_written_off_once_nobody_asks_the_card_any_more() -> Result<()> {
    it_is_settled_once(Instead::WriteOff, 0, Ends::Lost).await
}

/// Nobody asks the card any more, and nobody knows how that ended. Whether something else is taken beside it is for a person
/// to say, so a key is refused with the same words that a person can say yes to.
#[tokio::test]
async fn no_key_takes_anything_beside_a_charge_without_an_end() -> Result<()> {
    let mut x = a_request_is_out(Instead::ByHand("cash"), 0).await?;
    x.ends(Ends::Lost).await?;
    let key = x.w.key(&["billing.write"]).await?;
    let before = x.stands().await?;
    for how in ["cash", "check", "wire"] {
        for even_if_open in [false, true] {
            let what = json!({ "account_id": x.w.account(0), "amount_minor": LOCKER, "how": how, "reference": "1044", "invoice_id": x.press.bill, "even_if_open": even_if_open });
            let said = x.w.press_with_key(&key, &Press::new("/v1/payments".into(), what)).await?;
            ensure!(said.status == 409 && said.body["type"] == "no_final_answer", "a key brought a {how} with {even_if_open}: {} {}", said.status, said.body);
        }
    }
    let after = x.stands().await?;
    ensure!(before == after, "a refused key changed something: {before:?} became {after:?}");
    x.goes_through_now().await?;
    x.w.proven().await
}

/// The provider took the money and nobody heard, so the bill was paid in cash as well, and then the provider's word comes.
/// Pressing that somebody looked at it gives nothing back, so it stays on the list. It leaves the list once it was given
/// back, or once a person said why the member keeps it for what they buy next.
async fn too_much_is_shown_until_it_is_gone(is_kept: bool) -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    w.goes_silent(0, true).await?;
    let charge = w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    let charge = charge["id"].as_str().context("the charge has no number")?.to_string();
    w.until_asked_to_the_end(&charge).await?;
    ensure!(w.times_taken().await? == 2 && w.is_open(&charge).await?, "the money was not taken in silence, so this story shows nothing");
    let cash = w.prepares(0, Instead::ByHand("cash"), LOCKER, &locker).await?;
    w.settles(0, &cash).await?.done()?;
    w.paid_late(0, LOCKER);
    w.speaks(0).await?;
    w.deliver().await?;
    for day in 0..3 {
        ensure!(!w.to_look_at(0).await?.is_empty(), "they paid twice, and {day} days later no list says so");
        let said = w.at_the_desk(&format!("/v1/payments/{charge}/looked"), Value::Null).await?;
        ensure!(said.status == 409 && said.body["type"] == "paid_twice", "what was paid twice was taken off the list: {} {}", said.status, said.body);
        w.holds().await?;
        w.days(1).await?;
    }
    if is_kept {
        let keeps = Press::new(format!("/v1/payments/{charge}/keep-credit"), json!({ "reason": "They want it for the next locker" }));
        let key = w.key(&["billing.write"]).await?;
        let said = w.press_with_key(&key, &keeps).await?;
        ensure!(said.status == 403, "a key decided what becomes of money that was paid twice: {} {}", said.status, said.body);
        ensure!(!w.to_look_at(0).await?.is_empty(), "a key was refused, and took it off the list all the same");
        let who = w.sign_in().await?;
        w.press(&who, &keeps).await?.done()?;
        w.rents_a_locker(0, LOCKER).await?;
        w.days(1).await?;
    } else {
        // Until somebody decides, it pays nothing that they buy.
        w.rents_a_locker(0, LOCKER).await?;
        w.days(1).await?;
        ensure!(w.owes(0).await? == LOCKER, "the next bill was paid with what nobody has decided about");
        ensure!(w.refund(0, &charge, true).await?, "what was paid twice cannot be given back");
        w.deliver().await?;
    }
    let owes = if is_kept { 0 } else { LOCKER };
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (owes, 0), "nothing is too much any more, and they stand at {stands:?}");
    ensure!(w.to_look_at(0).await?.is_empty(), "nothing is too much any more, and the list still says so: {:?}", w.to_look_at(0).await?);
    ensure!(w.times_taken().await? == 2, "the card was charged again");
    w.proven().await
}

#[tokio::test]
async fn what_was_paid_twice_stays_on_a_list_until_it_is_given_back() -> Result<()> {
    too_much_is_shown_until_it_is_gone(false).await
}

#[tokio::test]
async fn what_was_paid_twice_stays_on_a_list_until_somebody_says_why_it_is_kept() -> Result<()> {
    too_much_is_shown_until_it_is_gone(true).await
}
