//! Stories of a payer who pays by themselves on the provider's page. While that page is open, being
//! paid on, or unknown, nothing else may take the same money, and no missing answer means that
//! nobody paid.

use std::future::poll_fn;
use std::task::Poll;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Event, Next};
use harbor_proof::beside::Stop;
use harbor_proof::page::{CLOSE, Habits, OnPage, PAGE};
use harbor_proof::person::Press;
use harbor_proof::reader::AtReader;
use harbor_proof::relay::{Cut, places};
use harbor_proof::stands::notes;
use harbor_proof::world::{Member, PRICE, World, shopper};
use serde_json::json;

/// The provider says as little as the documentation allows about a payment that was only begun.
const SILENT: Habits = Habits { shows_begun: false, remembers_begun: false };
const OPEN: Habits = Habits { shows_begun: true, remembers_begun: true };

fn empty_card(times: usize) -> Vec<Next> {
    vec![Next::Refuse("12".into()); times]
}

/// A member's card was empty on the day of the run. It would work again now, so Harbor could take
/// the money a second time. They have a link.
async fn somebody_owes(kind: &str, habits: Habits) -> Result<(World, String)> {
    somebody_owes_in(World::open(vec![Member::card()]).await?, kind, habits).await
}

async fn somebody_owes_in(mut w: World, kind: &str, habits: Habits) -> Result<(World, String)> {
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

/// They have begun to pay on the page and still confirm it with their bank, and come to the desk with cash. The provider
/// closes the page and says nothing of what was begun, so its answer does not mean that nobody pays there any more.
async fn they_confirm_with_their_bank(at_stripe: bool) -> Result<()> {
    for habits in [OPEN, SILENT] {
        let one = vec![Member::card()];
        let w = if at_stripe { World::open_with_stripe(one).await? } else { World::open(one).await? };
        let (mut w, link) = somebody_owes_in(w, "card", habits).await?;
        let page = w.page_behind(&link).await?;
        ensure!(w.on_page(&page, OnPage::Begins).await?, "nothing could be begun on the page");
        for minutes in [0, 5, 10] {
            w.minutes(minutes)?;
            ensure!(!w.cash(0, PRICE).await?, "cash was taken while they were confirming the same with their bank ({habits:?})");
        }
        ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
        w.deliver().await?;
        w.days(9).await?;
        ensure!(w.times_taken().await? == 1 && w.owes(0).await? == 0, "it was not paid once");
        w.proven().await?;
    }
    Ok(())
}

#[tokio::test]
async fn no_cash_is_taken_while_they_confirm_with_their_bank() -> Result<()> {
    they_confirm_with_their_bank(false).await
}

#[tokio::test]
async fn no_cash_is_taken_while_they_confirm_with_their_bank_at_stripe() -> Result<()> {
    they_confirm_with_their_bank(true).await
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

/// Somebody new has no way to pay on file, and pays the first month from a bank account on the page. Five days
/// after the bank said yes it takes the money back. The membership went on in between, so the month is owed again,
/// staff are told, and nothing takes it by itself. The next month is billed as always.
#[tokio::test]
async fn a_first_month_paid_from_a_bank_comes_back_after_days() -> Result<()> {
    let mut w = World::open(vec![Member::with_nothing(), Member::card()]).await?;
    w.bill().await?;
    let link = w.link_to_pay(0, "bank", OPEN).await?;
    let page = w.page_behind(&link).await?;
    ensure!(w.on_page(&page, OnPage::PaysByDebit).await?, "the page takes no debit");
    w.comes_back(&link).await?;
    let debit = w.book().await?.charges.last().map(|c| c.psp.clone()).unwrap_or_default();
    w.days(2).await?;
    w.bank(Event::Settle { payment: debit.clone() }).await?;
    w.deliver().await?;
    w.holds().await?;
    ensure!(!w.charge(0, PRICE, None).await?.went()?, "PAID TWICE: a month that was paid from a bank could be charged again");
    w.days(5).await?;
    w.bank(Event::Chargeback { payment: debit, reason: "R01 Insufficient funds".into() }).await?;
    w.deliver().await?;
    w.days(1).await?;
    let debt = w.debt(0).await.context("NOBODY IS TOLD that the bank took the first month back")?;
    ensure!(debt["due_minor"] == PRICE, "they owe one month: {debt}");
    w.days(9).await?;
    ensure!(w.times_taken().await? == 2, "PAID TWICE: something was taken by itself after the bank took the first month back");
    w.until("2031-04-02", true).await?;
    w.bill().await?;
    w.days(9).await?;
    let debt = w.debt(0).await?;
    ensure!(debt["due_minor"] == 2 * PRICE, "they owe March and April, each once: {debt}");
    ensure!(w.cash(0, 2 * PRICE).await?, "the desk could not take what is owed");
    ensure!(!w.cash(0, PRICE).await?, "PAID TWICE: the desk took more than is owed");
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
    w.going_back_waits_for(0).await?;
    ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
    w.deliver().await?;
    w.half_hours(4).await?;
    w.give_back().await?;
    ensure!(!w.on_page(&page, OnPage::Pays).await?, "the page still takes money after they went back");
    w.old_run().await?;
    w.follow().await?;
    w.proven().await
}

/// Longer than Harbor waits for a connection to its database. Whatever takes more hangs.
const LIMIT: Duration = Duration::from_secs(45);

async fn in_time<T>(what: &str, does: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(LIMIT, does).await.with_context(|| format!("{what} hung for {} seconds", LIMIT.as_secs()))?
}

/// Does all of it at the same time, and gives the first thing that went wrong once all has ended.
async fn all(does: Vec<impl Future<Output = Result<()>>>) -> Result<()> {
    let (mut left, mut wrong) = (does.into_iter().map(Box::pin).collect::<Vec<_>>(), Ok(()));
    poll_fn(|now| {
        left.retain_mut(|one| match one.as_mut().poll(now) {
            Poll::Pending => true,
            Poll::Ready(said) => {
                if wrong.is_ok() {
                    wrong = said;
                }
                false
            }
        });
        if left.is_empty() { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    wrong
}

/// Everything that asks for the same payers at one moment, while one of them has a page open: staff
/// go back, the page is paid, a run starts, and the payer and the desk ask after the page. There are
/// more of them than Harbor has connections to its database, and none may wait for another for ever.
async fn everything_at_once(round: u64) -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 4]).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    let bill = w.rents_a_locker(0, 5_000).await?;
    let run = w.approved_preview().await?;
    let link = w.link_to_pay(0, "card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    // Another one is a little ahead in each round.
    let turn = |place: u64| tokio::time::sleep(Duration::from_millis((round + place) % 5 * 15));
    let goes_back = async |place| {
        turn(place).await;
        in_time("going back", w.ask_to_give_back()).await
    };
    let starts = async {
        turn(1).await;
        in_time("starting the run", w.starts(&run)).await
    };
    let pays = async {
        turn(2).await;
        w.on_page(&page, OnPage::Pays).await?;
        in_time("the notice of the page", w.deliver()).await.map(drop)
    };
    let looks = async |place| {
        turn(place).await;
        in_time("the payer who comes back", w.is_impatient(&link)).await
    };
    let presses = async |place| {
        turn(place).await;
        in_time("a charge at the desk", w.charge(0, 5_000, Some(&bill))).await?.went().map(drop)
    };
    // A server has ten connections. A function has two or four, and each of these gets one of its own.
    let many = if w.cloud().is_some() { 6 } else { 20 };
    let (mut desk, mut payer) = (Vec::new(), Vec::new());
    for place in 0..many {
        desk.push(presses(place));
        payer.push(looks(place));
    }
    let (one, other, started, paid, desk, payer) = tokio::join!(goes_back(0), goes_back(3), starts, pays, all(desk), all(payer));
    paid?;
    desk?;
    payer?;
    let (back, started) = (one? | other?, started?);
    eprintln!("round {round}: they went back: {back}, the run began: {started}");
    if started {
        in_time("the run", w.go_on_without_word(&run)).await?;
    }
    if back {
        in_time("the way back", w.they_went_back()).await?;
        w.old_run().await?;
        w.follow().await?;
    } else if !started {
        ensure!(w.starts(&run).await?, "the run cannot be started any more");
        in_time("the run", w.go_on_without_word(&run)).await?;
    }
    w.deliver().await?;
    w.half_hours(3).await?;
    w.days(2).await?;
    w.proven().await
}

#[tokio::test]
async fn nothing_hangs_when_all_want_the_same_payer() -> Result<()> {
    for round in 0..places().min(40) {
        everything_at_once(round).await.with_context(|| format!("round {round}"))?;
    }
    Ok(())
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
    let key = w.key(&["billing.read", "billing.write", "settings.manage"]).await?;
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

const DESK: &str = "V400m-100000001";

/// The payer is confirming on the page when they are asked for a card at the desk as well.
#[tokio::test]
async fn a_reader_takes_nothing_while_a_page_is_open() -> Result<()> {
    let (mut w, link) = somebody_owes("card", SILENT).await?;
    let reader = w.add_reader(DESK).await?;
    w.at_reader(DESK, vec![AtReader::Pays { shopper: shopper(0) }]).await?;
    let page = w.page_behind(&link).await?;
    w.on_page(&page, OnPage::Begins).await?;
    w.pay_at_reader(&reader, 0, PRICE).await?.went()?;
    ensure!(w.times_taken().await? == 0, "the reader took the money while a page was open");
    ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
    w.deliver().await?;
    w.half_hours(4).await?;
    w.days(9).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.proven().await
}

/// The other way round: the reader waits for a card when the payer opens the link on their phone.
#[tokio::test]
async fn there_is_no_page_while_a_reader_waits_for_a_card() -> Result<()> {
    let (mut w, link) = somebody_owes("card", OPEN).await?;
    let reader = w.add_reader(DESK).await?;
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    w.pay_at_reader(&reader, 0, PRICE).await?.went()?;
    // It may be refused or told to wait. What counts is what the provider was asked for.
    if let Err(why) = w.open_link(&link).await {
        eprintln!("the link was not opened: {why:#}");
    }
    ensure!(w.book().await?.pages.is_empty(), "there is a page to pay on while the reader waits for a card");
    w.minutes(2)?;
    w.bank(Event::FinishAtReader { device: DESK.into(), shopper: shopper(0) }).await?;
    w.days(9).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.proven().await
}

/// Far more than one place needs, which is about ten seconds.
const AT_ONE_CUT: Duration = Duration::from_secs(180);

/// Gives whether the power went off.
async fn pays_through_a_power_cut(w: &mut World, link: &str, cut: Cut) -> Result<bool> {
    let off = w.open_link_through_a_power_cut(link, cut).await?;
    // Refused when Harbor already asked for a page, and allowed when it had not come to that.
    w.charge(0, PRICE, None).await?.went()?;
    w.minutes(11)?;
    w.pages_are_asked_about().await?;
    let now = w.open_link(link).await?;
    ensure!(w.book().await?.pages.len() <= 1, "there are two pages for one bill");
    if now["state"] == "ready" {
        w.on_page(now["url"].as_str().unwrap_or_default(), OnPage::Pays).await?;
    }
    w.deliver().await?;
    w.half_hours(5).await?;
    w.days(9).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    Ok(off)
}

#[tokio::test]
async fn a_page_is_made_once_when_the_power_was_cut() -> Result<()> {
    let (w, link) = somebody_owes("card", OPEN).await?;
    let all = w.statements_to_open(&link).await?;
    // Only one world can be open.
    drop(w);
    let step = (all / places()).max(1);
    let (mut cut_off, mut tried, mut longest) = (0, 0, Duration::ZERO);
    for at in (1..=all).step_by(usize::try_from(step)?) {
        for cut in [Cut::Before(at), Cut::After(at)] {
            tried += 1;
            let place = || format!("the power was cut {cut:?} of {all}");
            // The world is waited for before the time begins, since other stories have theirs open first.
            let (w, link) = somebody_owes("card", OPEN).await?;
            let begun = Instant::now();
            let (w, off) = w.within(AT_ONE_CUT, async |w| pays_through_a_power_cut(w, &link, cut).await).await.with_context(place)?;
            cut_off += u64::from(off);
            longest = longest.max(begun.elapsed());
            tokio::time::timeout(AT_ONE_CUT, w.proven())
                .await
                .with_context(|| format!("holding the books against each other took too long, and {}", place()))?
                .with_context(place)?;
        }
    }
    notes(&format!("the power went {cut_off} times at {tried} places of {all} statements, and the slowest took {longest:.0?}"))?;
    // Counting differs a little from one time to the next, so the last places can be missed.
    ensure!(cut_off * 10 >= tried * 7, "the power went only {cut_off} times of {tried}");
    Ok(())
}

#[tokio::test]
async fn a_company_pays_its_part_on_a_page_once() -> Result<()> {
    const PART: i64 = 10_000;
    let mut w = World::open(vec![Member::card()]).await?;
    let company = w.company_pays(0, PART, "visa").await?;
    w.next(company, empty_card(1)).await?;
    w.bill().await?;
    let link = w.link_to_pay(company, "card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    w.on_page(&page, OnPage::Begins).await?;
    ensure!(!w.charge(company, PART, None).await?.went()?, "the company's card was charged while its page was open");
    ensure!(!w.cash(company, PART).await?, "cash was taken for the company while its page was open");
    ensure!(w.on_page(&page, OnPage::Confirms).await?, "what was begun could not be confirmed");
    w.comes_back(&link).await?;
    w.deliver().await?;
    w.days(9).await?;
    ensure!(w.times_taken().await? == 2, "the member and the company did not pay once each");
    w.proven().await
}

/// The payer types a card in themselves, so what the bank says about another one does not stop them. They pay once.
async fn a_page_after_news(news: fn(String) -> Event) -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    let earlier = w.last_taken(0).await?;
    let locker = w.rents_a_locker(0, 2_500).await?;
    ensure!(!locker.is_empty(), "there is no bill to pay");
    let link = w.link_to_pay(0, "card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    w.bank(news(earlier)).await?;
    w.deliver().await?;
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page takes no card any more");
    w.comes_back(&link).await?;
    w.deliver().await?;
    w.days(3).await?;
    ensure!(w.times_taken().await? == 2, "the page was not paid once");
    w.proven().await
}

#[tokio::test]
async fn a_page_is_paid_once_after_a_dispute() -> Result<()> {
    a_page_after_news(|payment| Event::Chargeback { payment, reason: "10.4 Other fraud".into() }).await
}

#[tokio::test]
async fn a_page_is_paid_once_after_a_report_of_fraud() -> Result<()> {
    a_page_after_news(|payment| Event::FraudReported { payment }).await
}

#[tokio::test]
async fn a_page_is_paid_once_after_the_stored_card_is_gone() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.rents_a_locker(0, 2_500).await?;
    let link = w.link_to_pay(0, "card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    w.card_is_gone(0).await?;
    w.bar(0, "the card is gone")?;
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page takes no card any more");
    w.comes_back(&link).await?;
    w.deliver().await?;
    w.days(3).await?;
    ensure!(w.times_taken().await? == 1, "the page was not paid once");
    w.proven().await
}

/// The page is open when the news comes, and then the bill is paid at the desk. The page takes nothing after that.
#[tokio::test]
async fn a_page_opened_before_a_report_of_fraud_takes_nothing_after_cash() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    let payment = w.last_taken(0).await?;
    w.rents_a_locker(0, 2_500).await?;
    let link = w.link_to_pay(0, "card", OPEN).await?;
    let page = w.page_behind(&link).await?;
    w.bank(Event::FraudReported { payment }).await?;
    w.deliver().await?;
    ensure!(!w.cash(0, 2_500).await?, "cash was taken while a page was open");
    w.half_hours(3).await?;
    ensure!(w.cash(0, 2_500).await?, "nobody can take the money an hour and a half after the page was closed");
    ensure!(!w.on_page(&page, OnPage::Pays).await?, "PAID TWICE: the page still took it after the desk did");
    w.days(3).await?;
    ensure!(w.times_taken().await? == 1, "more than the month was taken from a card");
    w.proven().await
}
