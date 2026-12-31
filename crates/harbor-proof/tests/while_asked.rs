//! A request to charge has left, and nobody can call it back. Until Harbor is through with asking, nobody can settle the
//! same bill another way, not even by saying that this is taken as well. It takes seconds, and then either the card paid
//! it, or the other way goes and nothing leaves any more.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use chrono::Datelike;
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::page::{CLOSE, Habits, OnPage};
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

async fn until_april(w: &mut World) -> Result<()> {
    while w.today()?.month() < 4 {
        w.days(1).await?;
    }
    Ok(())
}

async fn a_request_is_out(instead: Instead, lost_before: usize) -> Result<Out> {
    let mut w = World::open(vec![Member::card(), Member::card()]).await?;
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

    /// The gift card was refused. All that was on it still is, and the account has nothing of it.
    async fn nothing_was_used(&self) -> Result<()> {
        let account = self.w.get(&format!("/v1/billing/accounts/{}", self.w.account(0))).await?;
        let (left,): (i64,) = sqlx::query_as("SELECT sum(amount_minor)::bigint FROM billing.gift_card_move").fetch_one(&self.w.pool).await?;
        ensure!(account["credit_minor"] == 0 && left == self.press.amount, "a gift card was refused, it holds {left} now, and the account shows {account}");
        Ok(())
    }

    /// The card has paid the bill, and as much came in once more. It stays the payer's to the cent: Harbor shows it as credit,
    /// and the card is asked for that much less in April.
    async fn pays_for_the_next_month(mut self) -> Result<()> {
        let account = self.w.get(&format!("/v1/billing/accounts/{}", self.w.account(0))).await?;
        let shown = (account["owes_minor"].as_i64(), account["credit_minor"].as_i64());
        ensure!(shown == (Some(0), Some(self.press.amount)), "{} came in twice, and Harbor shows this as owed and as credit: {shown:?}", self.press.amount);
        until_april(&mut self.w).await?;
        ensure!(self.w.times_taken().await? == self.before + 1, "something was taken before the next month was billed");
        self.w.bill().await?;
        let shopper = self.w.shopper(0);
        let last = self.w.book().await?.charges.iter().rfind(|c| c.shopper == shopper && c.state == State::Taken).map(|c| c.amount);
        ensure!(last == Some(PRICE - self.press.amount), "the credit was not used before the card, which paid {last:?} for April");
        self.w.proven().await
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
        let late = if instead == Instead::CreditNote { None } else { Some(x.w.settles(0, &x.press).await?) };
        match (late, instead) {
            // It is in the bank already, so it has to be somebody's.
            (Some(late), Instead::Deposit) => {
                late.done()?;
                return x.pays_for_the_next_month().await;
            }
            // Whoever has it can still give it to somebody else, and as credit they cannot.
            (Some(late), Instead::GiftCard) => {
                ensure!(late.status == 422 && late.body["field"] == "amount_minor", "nobody was asked whether more is meant: {} {}", late.status, late.body);
                x.nothing_was_used().await?;
                x.press.more_is_meant();
                x.w.settles(0, &x.press).await?.done()?;
                return x.pays_for_the_next_month().await;
            }
            (Some(late), _) => ensure!(late.status == 409, "it was settled a second time after the card had paid it: {} {}", late.status, late.body),
            (None, _) => {}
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

#[tokio::test]
async fn no_gift_card_is_used_while_the_card_is_asked() -> Result<()> {
    it_is_settled_once(Instead::GiftCard, 0, Ends::Taken).await
}

#[tokio::test]
async fn a_gift_card_is_used_once_nobody_asks_the_card_any_more() -> Result<()> {
    it_is_settled_once(Instead::GiftCard, 0, Ends::Lost).await
}

#[tokio::test]
async fn no_money_in_the_bank_is_put_against_a_bill_while_the_card_is_asked() -> Result<()> {
    it_is_settled_once(Instead::Deposit, 0, Ends::Taken).await
}

#[tokio::test]
async fn money_in_the_bank_is_put_against_a_bill_once_nobody_asks_the_card_any_more() -> Result<()> {
    it_is_settled_once(Instead::Deposit, 0, Ends::Lost).await
}

/// Harbor ended in the middle of asking, so nobody writes down that it is through. The desk is held up for some minutes and
/// not for good, and what was asked for once never counts as never sent.
#[tokio::test]
async fn cash_is_taken_some_minutes_after_the_power_was_cut_while_the_card_was_asked() -> Result<()> {
    let mut x = a_request_is_out(Instead::ByHand("cash"), 0).await?;
    x.w.power_cut().await?;
    x.w.start().await?;
    x.is_refused_meanwhile().await?;
    x.w.charges_are_lost(0, true).await?;
    x.w.charges_wait(0, false).await?;
    x.w.minutes(6)?;
    x.goes_through_now().await?;
    x.w.charges_are_lost(0, false).await?;
    x.w.ask_again(&x.charge).await?;
    ensure!(matches!(x.state().await?.as_str(), "sent" | "unknown"), "it was asked for, and Harbor says that it was not: {}", x.state().await?);
    x.w.days(2).await?;
    ensure!(x.w.times_taken().await? == x.before, "the card was charged for what was paid in cash");
    x.w.proven().await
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

/// The provider took the money for a locker and nobody heard, so it was paid in cash as well, and then the provider's word
/// comes. Gives the charge that was too much.
async fn is_paid_twice() -> Result<(World, String)> {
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
    Ok((w, charge))
}

/// The provider took the money and nobody heard, so the bill was paid in cash as well, and then the provider's word comes.
/// Pressing that somebody looked at it gives nothing back, so it stays on the list. It leaves the list once it was given
/// back, or once a person said why the member keeps it for what they buy next.
async fn too_much_is_shown_until_it_is_gone(is_kept: bool) -> Result<()> {
    let (mut w, charge) = is_paid_twice().await?;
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

/// The bank refused the month, and the payer has the page open on which they can pay it.
async fn a_page_is_open() -> Result<(World, String)> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    let link = w.link_to_pay(0, "card", Habits::default()).await?;
    let page = w.page_behind(&link).await?;
    Ok((w, page))
}

/// They come to the desk with cash instead. The page is closed at once, so nobody begins to pay there any more. What was begun
/// before can still arrive for a while, so the cash waits half an hour, or somebody says why it does not.
async fn cash_after_a_page_was_closed(with_a_reason: bool) -> Result<()> {
    let (mut w, page) = a_page_is_open().await?;
    only_a_reason_helps(&mut w, "page_open").await?;
    ensure!(!w.on_page(&page, OnPage::Pays).await?, "the desk asked for the money, and the page still takes it");
    if with_a_reason {
        let said = w.cash_with_a_reason(0, PRICE).await?;
        ensure!(said.status == 201 && said.body["note"].is_string(), "somebody said why, and was answered {}: {}", said.status, said.body);
    } else {
        w.minutes(20)?;
        ensure!(!w.cash(0, PRICE).await?, "what was begun on the page can still arrive, and cash was taken");
        w.half_hours(2).await?;
        ensure!(w.cash(0, PRICE).await?, "nobody can take the money an hour after the page was closed");
    }
    w.deliver().await?;
    w.half_hours(3).await?;
    w.days(9).await?;
    ensure!(w.times_taken().await? == 0 && w.owes(0).await? == 0, "the card was charged for what was paid in cash");
    w.proven().await
}

#[tokio::test]
async fn cash_waits_half_an_hour_after_a_page_was_closed() -> Result<()> {
    cash_after_a_page_was_closed(false).await
}

#[tokio::test]
async fn cash_is_taken_with_a_reason_after_a_page_was_closed() -> Result<()> {
    cash_after_a_page_was_closed(true).await
}

/// The month is settled another way while they have its page open. Whatever Harbor writes down at once, that page may not take
/// the same money afterwards.
#[tokio::test]
async fn a_page_takes_nothing_for_a_month_that_was_settled_another_way() -> Result<()> {
    for instead in [Instead::Deposit, Instead::CreditNote, Instead::WriteOff] {
        let (mut w, page) = a_page_is_open().await?;
        let bill = w.bill_for(0).await?;
        let press = w.prepares(0, instead, PRICE, &bill).await?;
        let said = w.settles(0, &press).await?;
        if said.status >= 300 {
            ensure!(said.status == 409, "{instead:?} was answered {}: {}", said.status, said.body);
            w.half_hours(2).await?;
            w.settles(0, &press).await?.done()?;
        }
        w.regular_work().await?;
        ensure!(!w.on_page(&page, OnPage::Pays).await?, "PAID TWICE: the month was settled with {instead:?}, and the page still took it");
        w.half_hours(3).await?;
        w.days(2).await?;
        ensure!(w.times_taken().await? == 0 && w.owes(0).await? == 0, "the month is not settled once after {instead:?}");
        w.proven().await?;
    }
    Ok(())
}

/// Half of the month came by wire. The page still asks for all of it, so it may take nothing, and the rest is taken once.
#[tokio::test]
async fn a_page_takes_no_whole_month_after_half_of_it_came() -> Result<()> {
    let (mut w, page) = a_page_is_open().await?;
    let bill = w.bill_for(0).await?;
    let half = w.prepares(0, Instead::Deposit, PRICE / 2, &bill).await?;
    w.settles(0, &half).await?.done()?;
    ensure!(w.owes(0).await? == PRICE - PRICE / 2, "half of the month came, and they owe {}", w.owes(0).await?);
    w.regular_work().await?;
    ensure!(!w.on_page(&page, OnPage::Pays).await?, "PAID TWICE: half of the month had come, and the page still took all of it");
    w.half_hours(3).await?;
    w.days(12).await?;
    ensure!(w.times_taken().await? == 1 && w.owes(0).await? == 0, "the rest was not taken once: {} is owed", w.owes(0).await?);
    w.proven().await
}

/// They have a page open for the next locker while nobody has decided about what they paid twice. That money pays nothing by
/// itself, so the page goes on asking. Once a person says that they keep it, it pays the locker, and the page may not as well.
async fn a_page_beside_what_was_paid_twice(is_kept: bool) -> Result<()> {
    let (mut w, charge) = is_paid_twice().await?;
    w.rents_a_locker(0, LOCKER).await?;
    let link = w.link_to_pay(0, "card", Habits::default()).await?;
    let page = w.page_behind(&link).await?;
    w.opened_beside_undecided(0, LOCKER).await?;
    w.half_hours(1).await?;
    w.regular_work().await?;
    if is_kept {
        let who = w.sign_in().await?;
        let keeps = Press::new(format!("/v1/payments/{charge}/keep-credit"), json!({ "reason": "They want it for this locker" }));
        w.press(&who, &keeps).await?.done()?;
        let stands = w.stands(0).await?;
        ensure!((stands.owes, stands.credit) == (0, 0), "they keep it for this locker, and right afterwards they stand at {stands:?}");
        is_told_what_it_paid(&w, &charge, 1).await?;
        w.regular_work().await?;
        ensure!(!w.on_page(&page, OnPage::Pays).await?, "PAID TWICE: their credit pays the locker, and the page still took it");
    } else {
        ensure!(w.on_page(&page, OnPage::Pays).await?, "nobody has decided about the money, and they cannot pay the next locker on their page");
    }
    w.deliver().await?;
    w.days(1).await?;
    let stands = w.stands(0).await?;
    let (taken, left) = if is_kept { (2, 0) } else { (3, LOCKER) };
    ensure!((stands.owes, stands.credit) == (0, left), "the next locker is not paid once: they stand at {stands:?}");
    ensure!(w.times_taken().await? == taken, "the provider took money {} times and not {taken}", w.times_taken().await?);
    ensure!(w.to_look_at(0).await?.is_empty() == is_kept, "the list of what was paid twice is wrong: {:?}", w.to_look_at(0).await?);
    w.proven().await
}

#[tokio::test]
async fn a_page_stays_open_beside_money_that_nobody_has_decided_about() -> Result<()> {
    a_page_beside_what_was_paid_twice(false).await
}

#[tokio::test]
async fn a_page_takes_nothing_once_somebody_says_that_credit_pays_it() -> Result<()> {
    a_page_beside_what_was_paid_twice(true).await
}

/// Activity says what the money of this payment paid once somebody kept it.
async fn is_told_what_it_paid(w: &World, payment: &str, bills: i64) -> Result<()> {
    let sql = "SELECT count(*), coalesce(sum((after->>'amount_minor')::bigint), 0)::bigint FROM platform.audit_log WHERE action = 'credit.used' AND after->>'with_id' = $1";
    let (lines, minor): (i64, i64) = sqlx::query_as(sql).bind(payment).fetch_one(&w.pool).await?;
    ensure!((lines, minor) == (bills, bills * LOCKER), "the credit paid {bills} bills, and Activity tells of {lines} with {minor}");
    Ok(())
}

/// The card is asked for the next locker at this moment, and a person says that they keep what they paid twice. That would pay
/// the same locker, so it has to wait. The card pays the locker, and what they keep pays a part of April before the card does.
#[tokio::test]
async fn nothing_is_kept_as_credit_while_the_card_is_asked() -> Result<()> {
    let (mut w, twice) = is_paid_twice().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    w.charges_wait(0, true).await?;
    let charge = w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    let charge = charge["id"].as_str().context("the charge has no number")?.to_string();
    w.until_one_stands_at_the_door(0).await?;
    w.asked_beside_undecided(0, &charge, LOCKER).await?;
    ensure!(w.times_taken().await? == 2 && w.is_open(&charge).await?, "the request did not wait, so this story shows nothing");
    let who = w.sign_in().await?;
    let keeps = || Press::new(format!("/v1/payments/{twice}/keep-credit"), json!({ "reason": "They want it for this locker" }));
    let before = format!("{:?}", w.stands(0).await?);
    for time in ["the first time", "again"] {
        let said = w.press(&who, &keeps()).await?;
        ensure!(
            said.status == 409 && said.body["type"] == "being_asked",
            "PAID TWICE: the card is being asked, and {time} their credit paid it too: {} {}",
            said.status,
            said.body
        );
    }
    let after = format!("{:?}", w.stands(0).await?);
    ensure!(before == after, "a refused press changed something: {before} became {after}");
    is_told_what_it_paid(&w, &twice, 0).await?;
    ensure!(!w.to_look_at(0).await?.is_empty(), "the press was refused, and what they paid twice is on no list");
    w.charges_wait(0, false).await?;
    w.until_asked_to_the_end(&charge).await?;
    w.deliver().await?;
    w.press(&who, &keeps()).await?.done()?;
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, LOCKER), "the card paid the locker, they keep the rest, and they stand at {stands:?}");
    until_april(&mut w).await?;
    w.bill().await?;
    w.holds().await?;
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, 0), "what they kept did not pay a part of April: {stands:?}");
    let last = w.book().await?.charges.iter().rfind(|c| c.state == State::Taken).map(|c| c.amount);
    ensure!(last == Some(PRICE - LOCKER) && w.times_taken().await? == 4, "what they kept was not used before the card, which paid {last:?} for April");
    w.proven().await
}

/// The month is worked out while what came twice still waits for a person, and shows the whole price. Then a person keeps it as
/// credit and starts the run, so the credit pays first.
#[tokio::test]
async fn credit_that_is_kept_after_the_preview_pays_before_the_card() -> Result<()> {
    let (mut w, twice) = is_paid_twice().await?;
    until_april(&mut w).await?;
    let run = w.preview().await?;
    let who = w.sign_in().await?;
    let keeps = Press::new(format!("/v1/payments/{twice}/keep-credit"), json!({ "reason": "They want it for April" }));
    w.press(&who, &keeps).await?.done()?;
    w.got_credit_since(&run, 0, LOCKER);
    w.presses_start(&run).await?.done()?;
    w.finished(&run).await?;
    ensure!(w.last_amount(0).await? == Some(PRICE - LOCKER), "{LOCKER} was kept before the start, and {:?} was taken for April", w.last_amount(0).await?);
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, 0), "April is paid, and they stand at {stands:?}");
    w.proven().await
}

/// The card paid a locker and got all of it back, and the bank returns that refund. So it is credit. Gives the payment.
/// The card is asked although `twice` brought as much before and waits for a person.
async fn a_refund_comes_back(w: &mut World, amount: i64, twice: Option<&str>) -> Result<String> {
    let before = w.stands(0).await?;
    let locker = w.rents_a_locker(0, amount).await?;
    let paid = w.charge(0, amount, Some(&locker)).await?.done()?;
    let paid = paid["id"].as_str().context("the payment has no number")?.to_string();
    w.until_asked_to_the_end(&paid).await?;
    w.deliver().await?;
    if let Some(twice) = twice {
        w.asked_beside_this(0, &paid, twice, amount).await?;
    }
    w.gives_back(0, &paid, amount).await?;
    w.deliver().await?;
    ensure!(w.last_refund_is(0).await? == "done", "the refund went out, and Harbor says {}", w.last_refund_is(0).await?);
    w.bank(Event::RefundFails { refund: w.last_refund().await?, told: true }).await?;
    w.deliver().await?;
    ensure!(w.last_refund_is(0).await? == "failed", "the bank returned the refund, and Harbor says {}", w.last_refund_is(0).await?);
    // Whether it pays an open bill at once or with the next try is the same to them.
    let now = w.stands(0).await?;
    ensure!(now.credit - now.owes == before.credit - before.owes + amount, "{amount} came back, they stood at {before:?}, and now at {now:?}");
    Ok(paid)
}

/// What of this payment still waits to be given back or kept, and nothing when none of it does.
async fn is_left_of(w: &World, payment: &str) -> Result<Option<i64>> {
    Ok(w.get(&format!("/v1/payments/{payment}")).await?["twice_minor"].as_i64())
}

/// The card pays only what the refund that came back does not.
#[tokio::test]
async fn a_refund_that_came_back_pays_a_part_of_the_next_month() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    let back = a_refund_comes_back(&mut w, LOCKER, None).await?;
    until_april(&mut w).await?;
    w.bill().await?;
    w.deliver().await?;
    let last = w.last_amount(0).await?;
    ensure!(last == Some(PRICE - LOCKER), "{LOCKER} of a refund came back, {PRICE} is due, and the card was charged {last:?}");
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, 0), "April is paid, and they stand at {stands:?}");
    ensure!(is_left_of(&w, &back).await?.is_none(), "all of it was used, and {:?} is still said to wait", is_left_of(&w, &back).await?);
    w.days(9).await?;
    ensure!(w.times_taken().await? == 3, "the card was charged again");
    w.proven().await
}

/// The card was refused for the month, and the refund comes back before Harbor tries it again.
#[tokio::test]
async fn a_refund_that_came_back_pays_a_part_of_a_month_that_is_tried_again() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    w.deliver().await?;
    ensure!(w.owes(0).await? == PRICE && w.times_taken().await? == 0, "the month was paid, so this story shows nothing");
    a_refund_comes_back(&mut w, LOCKER, None).await?;
    w.days(12).await?;
    let last = w.last_amount(0).await?;
    ensure!(last == Some(PRICE - LOCKER), "{LOCKER} of a refund came back, {PRICE} was open, and the card was charged {last:?}");
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, 0), "the month is paid, and they stand at {stands:?}");
    ensure!(w.times_taken().await? == 2, "the card was charged more than once for the month");
    w.proven().await
}

/// More came back than the month costs. The card is not charged, and only what is left waits for a person.
#[tokio::test]
async fn a_refund_that_came_back_pays_the_whole_month_and_the_rest_waits() -> Result<()> {
    const MORE: i64 = 700;
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    let back = a_refund_comes_back(&mut w, PRICE + MORE, None).await?;
    until_april(&mut w).await?;
    w.bill().await?;
    w.deliver().await?;
    ensure!(w.times_taken().await? == 2, "a refund that came back pays April, and the card was charged {:?}", w.last_amount(0).await?);
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, MORE), "April is paid, {MORE} is left, and they stand at {stands:?}");
    ensure!(is_left_of(&w, &back).await? == Some(MORE), "{MORE} is left, and {:?} is said to wait", is_left_of(&w, &back).await?);
    ensure!(!w.to_look_at(0).await?.is_empty(), "nobody is told that {MORE} still has to go back");
    w.days(9).await?;
    ensure!(w.times_taken().await? == 2, "the card was charged for what was paid");
    w.proven().await
}

/// They have a refund that came back and money that came twice. The first pays a part of April. The second pays nothing until a
/// person keeps it.
#[tokio::test]
async fn only_the_refund_that_came_back_pays_beside_money_that_came_twice() -> Result<()> {
    let (mut w, twice) = is_paid_twice().await?;
    let back = a_refund_comes_back(&mut w, LOCKER, Some(&twice)).await?;
    until_april(&mut w).await?;
    w.bill().await?;
    w.deliver().await?;
    let april = w.book().await?.charges.iter().rfind(|c| c.state == State::Taken).map(|c| c.reference.clone()).context("nothing was taken")?;
    w.asked_beside_this(0, &april, &twice, LOCKER).await?;
    w.holds().await?;
    let last = w.last_amount(0).await?;
    ensure!(last == Some(PRICE - LOCKER), "a refund of {LOCKER} came back, {LOCKER} came twice, and the card was charged {last:?} for April");
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, LOCKER), "nobody has decided about what came twice, and they stand at {stands:?}");
    ensure!(is_left_of(&w, &twice).await? == Some(LOCKER), "{LOCKER} came twice, and {:?} is said to wait", is_left_of(&w, &twice).await?);
    ensure!(is_left_of(&w, &back).await?.is_none(), "April used the refund, and {:?} of it is still said to wait", is_left_of(&w, &back).await?);
    let who = w.sign_in().await?;
    w.press(&who, &Press::new(format!("/v1/payments/{twice}/keep-credit"), json!({ "reason": "They want it for the next locker" }))).await?.done()?;
    w.rents_a_locker(0, LOCKER).await?;
    w.days(1).await?;
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, 0), "what they kept did not pay the next locker: {stands:?}");
    w.proven().await
}

/// They have paid on the page, and nobody has told Harbor yet. No reason helps then.
#[tokio::test]
async fn no_cash_is_taken_for_what_was_just_paid_on_a_page() -> Result<()> {
    let (mut w, page) = a_page_is_open().await?;
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page takes no card");
    ensure!(!w.cash(0, PRICE).await?, "PAID TWICE: cash was taken for what was paid on the page");
    let said = w.cash_with_a_reason(0, PRICE).await?;
    ensure!(said.status == 409, "PAID TWICE: with a reason cash was taken for what was paid on the page: {} {}", said.status, said.body);
    w.deliver().await?;
    w.days(2).await?;
    ensure!(w.times_taken().await? == 1 && w.owes(0).await? == 0, "it was not paid once");
    w.proven().await
}

/// What a person has to say before they take cash beside something that can still be paid. A yes alone is not enough, and a
/// key can give no reason.
async fn only_a_reason_helps(w: &mut World, kind: &str) -> Result<()> {
    let cash = json!({ "account_id": w.account(0), "amount_minor": PRICE, "how": "cash" });
    let mut yes = cash.clone();
    yes["even_if_open"] = true.into();
    for body in [cash.clone(), yes] {
        let pressed = Instant::now();
        let said = w.at_the_desk("/v1/payments", body.clone()).await?;
        ensure!(said.status == 409 && said.body["type"] == kind, "{body} was answered {}: {}", said.status, said.body);
        ensure!(pressed.elapsed() < ANSWERED_WITHIN, "the desk heard after {:?}", pressed.elapsed());
    }
    let mut why = cash;
    why["open_reason"] = "They stand here with the money".into();
    let key = w.key(&["billing.write"]).await?;
    w.refused_to_a_key(&key, &Press::new("/v1/payments".into(), why)).await?;
    let hand = w.payments(0).await?.iter().filter(|p| p["cause"] != "link" && p["state"] == "paid").count();
    ensure!(hand == 0, "a refused press wrote a payment down");
    Ok(())
}

async fn is_on_the_list_as_paid_twice(mut w: World, taken: usize) -> Result<()> {
    w.paid_late(0, PRICE);
    w.deliver().await?;
    ensure!(!w.to_look_at(0).await?.is_empty(), "they paid twice, and no list says so");
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, PRICE), "they paid twice, and stand at {stands:?}");
    ensure!(w.times_taken().await? == taken, "something was taken once more");
    w.days(2).await?;
    ensure!(!w.to_look_at(0).await?.is_empty(), "they paid twice, nobody gave it back, and it is off the list");
    w.proven().await
}

/// The provider does not say that the page is closed, so they can pay there as well, and then they do.
#[tokio::test]
async fn cash_beside_a_page_that_stays_open_takes_a_reason() -> Result<()> {
    let (mut w, page) = a_page_is_open().await?;
    w.next_at(CLOSE, vec![Next::LoseRequest; 40]).await?;
    only_a_reason_helps(&mut w, "page_open").await?;
    let said = w.cash_with_a_reason(0, PRICE).await?;
    ensure!(said.status == 201 && said.body["note"].is_string(), "somebody said why, and was answered {}: {}", said.status, said.body);
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page was closed, so this story shows nothing");
    is_on_the_list_as_paid_twice(w, 1).await
}

/// The bank has the debit already and nobody can call it back.
#[tokio::test]
async fn cash_beside_a_debit_that_the_bank_has_takes_a_reason() -> Result<()> {
    let mut w = World::open(vec![Member::debit()]).await?;
    w.bill().await?;
    w.deliver().await?;
    only_a_reason_helps(&mut w, "with_bank").await?;
    let said = w.cash_with_a_reason(0, PRICE).await?;
    ensure!(said.status == 201 && said.body["note"].is_string(), "somebody said why, and was answered {}: {}", said.status, said.body);
    let debit = w.last_taken(0).await?;
    w.bank(Event::Settle { payment: debit }).await?;
    is_on_the_list_as_paid_twice(w, 1).await
}
