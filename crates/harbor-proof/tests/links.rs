//! Stories of a payer who pays by themselves on the provider's page. While that page is open, being
//! paid on, or unknown, nothing else may take the same money, and no missing answer means that
//! nobody paid.

use anyhow::{Result, ensure};
use harbor_proof::bank::{Event, Next};
use harbor_proof::beside::Stop;
use harbor_proof::page::{CLOSE, Habits, OnPage, PAGE};
use harbor_proof::person::Press;
use harbor_proof::world::{Member, PRICE, World};
use serde_json::json;

/// The provider says as little as the documentation allows about a payment that was only begun.
const SILENT: Habits = Habits { shows_begun: false, remembers_begun: false };
const OPEN: Habits = Habits { shows_begun: true, remembers_begun: true };

fn empty_card(times: usize) -> Vec<Next> {
    vec![Next::Refuse("51".into()); times]
}

/// A member's card was empty on the day of the run. It would work again now, so Harbor could take
/// the money a second time. They have a link.
async fn somebody_owes(kind: &str, habits: Habits) -> Result<(World, String)> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, empty_card(1)).await?;
    w.bill().await?;
    let link = w.link_to_pay(0, kind, habits).await?;
    Ok((w, link))
}

/// Everything staff can do for the money while a page is open. None of it may take any.
async fn staff_try(w: &mut World) -> Result<()> {
    ensure!(!w.charge(0, PRICE, None).await?.went()?, "the card was charged while a page was open");
    ensure!(!w.cash(0, PRICE).await?, "cash was taken while a page was open");
    Ok(())
}

#[tokio::test]
async fn a_debt_is_paid_on_a_page_once() -> Result<()> {
    let (mut w, link) = somebody_owes("card", OPEN).await?;
    w.notices_come(2);
    let page = w.page_behind(&link).await?;
    ensure!(w.on_page(&page, OnPage::Refused).await?, "the page takes no card");
    w.deliver().await?;
    ensure!(w.waits_for_a_page(0).await?, "a no on the page was taken for its end");
    ensure!(w.page_behind(&link).await? == page, "there was another page after a no");
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page takes no other card after a no");
    w.comes_back(&link).await?;
    w.deliver().await?;
    w.days(9).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.proven().await
}

#[tokio::test]
async fn a_link_opened_twice_at_once_gives_one_page() -> Result<()> {
    let (mut w, link) = somebody_owes("card", OPEN).await?;
    let (a, b) = tokio::join!(w.open_link(&link), w.open_link(&link));
    a?;
    b?;
    let page = w.page_behind(&link).await?;
    // Another link replaces the first one, and there is still only one page.
    let other = w.link_to_pay(0, "card", OPEN).await?;
    w.open_link(&other).await?;
    ensure!(w.book().await?.pages.len() == 1, "there are {} pages for one bill", w.book().await?.pages.len());
    w.on_page(&page, OnPage::Pays).await?;
    w.deliver().await?;
    w.days(9).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.proven().await
}

/// The payer is confirming with their bank when somebody at the desk wants the same money.
#[tokio::test]
async fn staff_wait_for_a_payment_begun_on_a_page() -> Result<()> {
    for habits in [OPEN, SILENT] {
        let (mut w, link) = somebody_owes("card", habits).await?;
        let page = w.page_behind(&link).await?;
        w.on_page(&page, OnPage::Begins).await?;
        staff_try(&mut w).await?;
        w.minutes(5)?;
        staff_try(&mut w).await?;
        ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
        staff_try(&mut w).await?;
        w.deliver().await?;
        w.days(9).await?;
        ensure!(w.times_taken().await? == 1, "it was not paid once");
        w.proven().await?;
    }
    Ok(())
}

/// Nobody pays on the page. Staff get the money another way once it is certain that nobody will.
#[tokio::test]
async fn cash_is_taken_after_a_page_was_closed() -> Result<()> {
    let (mut w, link) = somebody_owes("card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    // The first request to close it is lost.
    w.next_at(CLOSE, vec![Next::LoseRequest]).await?;
    staff_try(&mut w).await?;
    w.half_hours(3).await?;
    ensure!(w.cash(0, PRICE).await?, "nobody can take the money an hour and a half after the page was closed");
    ensure!(!w.on_page(&page, OnPage::Pays).await?, "the page is still open after cash was taken");
    w.days(9).await?;
    ensure!(w.times_taken().await? == 0, "the card was charged as well");
    w.proven().await
}

/// The provider says that a page is closed and nothing of a payment begun on it, and hours later
/// that payment ends well. Nobody can prevent it, so somebody has to be shown it the same day.
#[tokio::test]
async fn money_that_comes_after_a_page_was_closed_is_shown() -> Result<()> {
    let (mut w, link) = somebody_owes("card", SILENT).await?;
    let page = w.page_behind(&link).await?;
    w.on_page(&page, OnPage::Begins).await?;
    staff_try(&mut w).await?;
    w.half_hours(4).await?;
    let cash = w.cash(0, PRICE).await?;
    ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
    if cash {
        w.paid_late(0, PRICE);
    }
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn two_payments_on_one_page_are_shown() -> Result<()> {
    let (mut w, link) = somebody_owes("card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    for how in [OnPage::Begins, OnPage::Begins, OnPage::Confirms, OnPage::Confirms] {
        ensure!(w.on_page(&page, how).await?, "the page did not let them");
    }
    w.paid_late(0, PRICE);
    w.deliver().await?;
    w.proven().await
}

/// The provider made the page and its answer was lost, or it never heard the question.
#[tokio::test]
async fn an_answer_about_a_page_is_lost() -> Result<()> {
    for lost in [Next::LoseAnswer, Next::LoseRequest] {
        let (mut w, link) = somebody_owes("card", OPEN).await?;
        w.next_at(PAGE, vec![lost]).await?;
        w.open_link(&link).await?;
        staff_try(&mut w).await?;
        w.minutes(2)?;
        // The second look may still find the closing that staff asked for.
        let now = w.open_link(&link).await?;
        ensure!(w.book().await?.pages.len() <= 1, "there are two pages for one bill");
        if now["state"] == "ready" {
            w.on_page(now["url"].as_str().unwrap_or_default(), OnPage::Pays).await?;
        }
        w.deliver().await?;
        w.half_hours(5).await?;
        w.days(9).await?;
        ensure!(w.times_taken().await? == 1, "it was not paid once");
        w.proven().await?;
    }
    Ok(())
}

#[tokio::test]
async fn the_notice_of_a_page_does_not_come_for_days() -> Result<()> {
    let (mut w, link) = somebody_owes("card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page takes no card");
    w.comes_back(&link).await?;
    w.nights_without_word(8).await?;
    staff_try(&mut w).await?;
    ensure!(w.times_taken().await? == 1, "it was taken again because no notice came");
    w.regular_work().await?;
    let look = w.payments(0).await?.iter().any(|p| p["cause"] == "link" && !p["look"].is_null());
    ensure!(look, "a payment without a notice for days is on no list");
    w.deliver().await?;
    w.days(2).await?;
    w.proven().await
}

/// Nobody touches anything: the page ends by itself, Harbor finds out, and the card is tried again.
#[tokio::test]
async fn a_page_nobody_paid_on_does_not_hold_the_debt_up() -> Result<()> {
    let (mut w, link) = somebody_owes("card", OPEN).await?;
    w.page_behind(&link).await?;
    w.minutes(61)?;
    w.regular_work().await?;
    w.minutes(31)?;
    w.regular_work().await?;
    ensure!(!w.waits_for_a_page(0).await?, "Harbor still waits for a page that ended");
    w.days(9).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.proven().await
}

#[tokio::test]
async fn a_debit_on_a_page_is_waited_for() -> Result<()> {
    let (mut w, link) = somebody_owes("bank", OPEN).await?;
    let page = w.page_behind(&link).await?;
    ensure!(w.on_page(&page, OnPage::PaysByDebit).await?, "the page takes no debit");
    w.comes_back(&link).await?;
    staff_try(&mut w).await?;
    w.days(4).await?;
    staff_try(&mut w).await?;
    let debit = w.book().await?.charges.last().map(|c| c.psp.clone()).unwrap_or_default();
    w.bank(Event::Settle { payment: debit }).await?;
    w.deliver().await?;
    w.days(5).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.proven().await
}

/// The next month is billed while the payer is on the page with the old bill.
#[tokio::test]
async fn a_month_is_billed_while_a_page_is_open() -> Result<()> {
    let mut w = World::open(vec![Member::with_a_spare_card(), Member::card()]).await?;
    w.next(0, empty_card(20)).await?;
    w.bill().await?;
    w.until("2031-04-02", true).await?;
    // From here on Harbor could charge them.
    ensure!(w.use_spare_card(0).await?, "the other card could not be chosen");
    let run = w.preview().await?;
    let link = w.link_to_pay(0, "card", SILENT).await?;
    let page = w.page_behind(&link).await?;
    w.on_page(&page, OnPage::Begins).await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished(&run).await?;
    ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
    w.deliver().await?;
    w.half_hours(4).await?;
    w.days(9).await?;
    w.proven().await
}

/// Somebody is to go back to the old system while their page is open. That system would charge them too.
#[tokio::test]
async fn nobody_goes_back_with_a_page_open() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.next(0, empty_card(1)).await?;
    w.harbor_run().await?;
    let link = w.link_to_pay(0, "card", SILENT).await?;
    let page = w.page_behind(&link).await?;
    w.on_page(&page, OnPage::Begins).await?;
    ensure!(!w.ask_to_give_back().await?, "they were given back while they were paying on a page");
    ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
    w.deliver().await?;
    w.half_hours(4).await?;
    w.give_back().await?;
    ensure!(!w.on_page(&page, OnPage::Pays).await?, "the page still takes money after they went back");
    w.old_run().await?;
    w.follow().await?;
    w.proven().await
}

/// A payment begun on a page never ends, as far as the provider says. Only a person who proved who
/// they are may stop waiting for it, and when the money comes after all, somebody is shown it.
#[tokio::test]
async fn a_person_lets_go_of_a_page_and_a_key_does_not() -> Result<()> {
    let (mut w, link) = somebody_owes("card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    w.on_page(&page, OnPage::Begins).await?;
    w.days(2).await?;
    w.regular_work().await?;
    staff_try(&mut w).await?;
    let payments = w.payments(0).await?;
    let waits = payments.iter().find(|p| p["cause"] == "link").and_then(|p| p["id"].as_str()).unwrap_or_default();
    let let_go = Press::new(format!("/v1/payments/{waits}/let-go"), json!({ "looked_there": true, "reason": "It is not in the provider's records" }));
    let key = w.key(&["billing.read", "billing.write", "billing.refund", "settings.manage"]).await?;
    w.refused_to_a_key(&key, &let_go).await?;
    let who = w.sign_in().await?;
    w.minutes(11)?;
    w.has_to_prove_again(&who, &let_go).await?;
    staff_try(&mut w).await?;
    let who = w.sign_in().await?;
    w.press(&who, &let_go).await?.done()?;
    ensure!(w.cash(0, PRICE).await?, "nobody can take the money after somebody let go of the page");
    ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
    w.paid_late(0, PRICE);
    w.deliver().await?;
    w.proven().await
}
