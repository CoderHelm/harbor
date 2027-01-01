//! Stories of days that open in a month whose run is over. They are on the list at once, and in the end each of them is billed
//! exactly once or still on the list, also when the next run does not come or passes the member over.

use anyhow::{Context, Result, ensure};
use chrono::Datelike;
use harbor_proof::beside::Stop;
use harbor_proof::plain;
use harbor_proof::stopped::Saving;
use harbor_proof::unbilled::Decides;
use harbor_proof::world::{FINANCE, Member, PRICE, World, causes};
use serde_json::json;

const MARCH: &str = "2031-03-01";
const APRIL: &str = "2031-04-01";
/// The first ten of the 31 days of March, which cost as much as the ten after them.
const TEN_DAYS: i64 = 4_161;
const THE_REST: i64 = PRICE - TEN_DAYS;

async fn until_month(w: &mut World, month: u32) -> Result<()> {
    while w.today()?.month() < month {
        w.days(1).await?;
    }
    Ok(())
}

async fn last_day(w: &World, day: &str) -> Result<()> {
    w.last_day(1, Some(day.parse()?)).await
}

async fn nothing_waits(w: &World) -> Result<()> {
    let waits = w.not_billed().await?;
    ensure!(waits.is_empty(), "everything is billed, and the list has {waits:?}");
    Ok(())
}

/// The run of March left the second out. A person decides about ten days while the tenth is their last one.
async fn ten_days_are(billed: bool) -> Result<World> {
    let mut w = World::with_one_left_out().await?;
    last_day(&w, "2031-03-10").await?;
    let ten = w.only_this_waits(1, MARCH, TEN_DAYS).await?;
    if billed {
        w.is_billed_and_paid(&ten).await?;
    } else {
        w.is_given_up(&ten).await?;
    }
    Ok(w)
}

/// The run itself bills the ten days, and then the member stays.
#[tokio::test]
async fn days_after_those_that_a_run_billed_are_listed_until_the_next_run() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    last_day(&w, "2031-03-10").await?;
    w.bill().await?;
    nothing_waits(&w).await?;
    w.last_day(1, None).await?;
    w.only_this_waits(1, MARCH, THE_REST).await?;
    until_month(&mut w, 4).await?;
    w.only_this_waits(1, MARCH, THE_REST).await?;
    w.bill().await?;
    w.rest().await?;
    nothing_waits(&w).await?;
    w.has_paid_exactly(1, 2 * PRICE).await?;
    w.proven().await
}

/// They stay ten days longer and are gone for good before the next run.
async fn leaves_for_good(billed: bool, april_ahead: bool) -> Result<()> {
    let mut w = ten_days_are(billed).await?;
    if april_ahead {
        // Two runs on one day charge a card twice, as somebody asked for both.
        w.days(1).await?;
        w.bill_month(APRIL.parse()?).await?;
    }
    last_day(&w, "2031-03-20").await?;
    w.only_this_waits(1, MARCH, TEN_DAYS).await?;
    let owes = if billed { 2 * TEN_DAYS } else { TEN_DAYS };
    for month in 4..=5 {
        until_month(&mut w, month).await?;
        w.bill().await?;
        w.rest().await?;
        nothing_waits(&w).await?;
        w.has_paid_exactly(1, owes).await?;
    }
    w.has_paid_exactly(0, 3 * PRICE).await?;
    w.owes_more(1, 2 * TEN_DAYS - 3 * PRICE);
    w.proven().await
}

#[tokio::test]
async fn whoever_leaves_after_a_bill_by_hand_pays_their_last_days_once() -> Result<()> {
    leaves_for_good(true, false).await
}

#[tokio::test]
async fn whoever_leaves_after_days_were_let_go_pays_their_last_days_once() -> Result<()> {
    leaves_for_good(false, false).await
}

#[tokio::test]
async fn whoever_leaves_after_april_was_billed_ahead_pays_their_last_days_once() -> Result<()> {
    leaves_for_good(true, true).await
}

/// Nobody bills April, and the run of May does not look at March.
#[tokio::test]
async fn the_last_days_stay_on_the_list_when_the_next_month_has_no_run() -> Result<()> {
    let mut w = ten_days_are(true).await?;
    last_day(&w, "2031-03-20").await?;
    until_month(&mut w, 5).await?;
    w.only_this_waits(1, MARCH, TEN_DAYS).await.context("two months later")?;
    w.bill().await?;
    w.rest().await?;
    w.is_billed_or_listed(1, 2 * TEN_DAYS).await?;
    w.owes_more(1, 2 * TEN_DAYS - 3 * PRICE);
    w.proven().await
}

/// The next run leaves the same member out again, and the one after that does not look at March.
#[tokio::test]
async fn the_days_stay_on_the_list_when_the_next_run_leaves_them_out_again() -> Result<()> {
    let mut w = ten_days_are(true).await?;
    w.last_day(1, None).await?;
    w.only_this_waits(1, MARCH, THE_REST).await?;
    until_month(&mut w, 4).await?;
    w.leaves_out(&[1]).await?;
    let waits = w.waits_in_all(1).await?;
    ensure!(waits == THE_REST + PRICE, "the rest of March and all of April are open, and the list says {:?}", w.waits_for(1).await?);
    until_month(&mut w, 5).await?;
    w.bill().await?;
    w.rest().await?;
    w.is_billed_or_listed(1, 3 * PRICE).await?;
    w.proven().await
}

/// What a second membership costs from the third of March, when it was sold, until a day of March.
fn sold_on_the_third(until: i64) -> i64 {
    plain::part(PRICE, until, 31) - plain::part(PRICE, 2, 31)
}

/// What the second member still has to pay for two memberships is on the list, and to the cent.
async fn waits_for_both(w: &World, amount: i64) -> Result<()> {
    let waits = w.waits_in_all(1).await?;
    ensure!(waits == amount, "the rest of March, April and May are open and come to {amount}, and the list says {:?}", w.waits_for(1).await?);
    Ok(())
}

/// A person lets the days of March go that a membership still has, and then the member does not leave after all.
async fn stays_after_days_were_let_go(w: &mut World, membership: &str, amount: i64) -> Result<()> {
    let open = w.waits_for(1).await?.into_iter().find(|u| u.membership == membership && u.month == MARCH);
    let open = open.with_context(|| format!("{amount} of March is open, and the list says nothing"))?;
    ensure!(open.amount == amount, "{amount} of March is open, and the list says {open:?}");
    w.is_given_up(&open).await?;
    w.takes_the_last_change_back(1).await
}

/// Three runs in a row leave the payer out. One of their two memberships ended early in the oldest of the months. In May a person
/// lets its days go, and then the member stays, which opens the others.
#[tokio::test]
async fn days_open_again_in_the_oldest_of_three_months_that_were_left_out() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.sells_for_a_year_at_least().await?;
    let second = w.buys_one_more(1, None).await?;
    w.leaves_out(&[1]).await?;
    w.leaves_early(&second, "2031-03-10").await?;
    for month in [4, 5] {
        until_month(&mut w, month).await?;
        w.leaves_out(&[1]).await?;
    }
    let (gone, all) = (sold_on_the_third(10), sold_on_the_third(31));
    waits_for_both(&w, 3 * PRICE + gone).await.context("before anything opened")?;
    stays_after_days_were_let_go(&mut w, &second, gone).await?;
    waits_for_both(&w, 5 * PRICE + all - gone).await?;
    until_month(&mut w, 6).await?;
    w.bill().await?;
    w.rest().await?;
    w.is_billed_or_listed(1, 7 * PRICE + all - gone).await?;
    w.owes_more(1, 3 * PRICE + all);
    w.proven().await
}

/// Sold after the run of March, and left out by the one of April. The days of March open after that, and then the run of May, which
/// does not look at March, leaves the member out as well.
#[tokio::test]
async fn days_that_open_before_a_newer_run_leaves_them_out_stay_on_the_list() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    w.sells_for_a_year_at_least().await?;
    let second = w.buys_one_more(1, None).await?;
    until_month(&mut w, 4).await?;
    w.leaves_out(&[1]).await?;
    w.leaves_early(&second, "2031-03-20").await?;
    let (gone, all) = (sold_on_the_third(20), sold_on_the_third(31));
    stays_after_days_were_let_go(&mut w, &second, gone).await?;
    until_month(&mut w, 5).await?;
    w.leaves_out(&[1]).await?;
    waits_for_both(&w, 4 * PRICE + all - gone).await?;
    until_month(&mut w, 6).await?;
    w.bill().await?;
    w.rest().await?;
    w.is_billed_or_listed(1, 7 * PRICE + all - gone).await?;
    w.owes_more(1, 3 * PRICE + all);
    w.proven().await
}

/// The run of March billed the days until the tenth. Those until the twentieth open after it, and a second run of March leaves the
/// member out. Then they stay, and the last days of March open as well.
#[tokio::test]
async fn days_that_open_after_a_second_run_of_the_month_left_some_out_are_listed_too() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    last_day(&w, "2031-03-10").await?;
    w.bill().await?;
    last_day(&w, "2031-03-20").await?;
    w.only_this_waits(1, MARCH, TEN_DAYS).await?;
    w.days(1).await?;
    w.leaves_out(&[1]).await?;
    w.only_this_waits(1, MARCH, TEN_DAYS).await?;
    w.last_day(1, None).await?;
    w.only_this_waits(1, MARCH, THE_REST).await.context("after the last days opened")?;
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    w.is_billed_or_listed(1, 2 * PRICE).await?;
    w.proven().await
}

/// A member buys a second membership, and its last day is said when the run of March is worked out already. The run bills the first
/// one, leaves the second one out because it changed, and says so. The run of April bills those days, once.
#[tokio::test]
async fn what_changed_under_a_run_is_listed_when_its_payer_got_a_bill_all_the_same() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let second = w.buys_one_more(1, None).await?;
    let (these, shown) = (sold_on_the_third(20), sold_on_the_third(31));
    let run = w.preview().await?;
    w.ends_the_one(&second, Some("2031-03-20")).await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished(&run).await?;
    w.paid_months([1, 1, 1]).await?;
    w.only_this_waits(1, MARCH, these).await.context("after the run left it out")?;
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    nothing_waits(&w).await?;
    w.has_paid_exactly(1, 2 * PRICE + these).await?;
    w.is_named_as_left_out(&run, 1, &second, shown).await?;
    w.owes_more(1, these);
    w.proven().await
}

/// What happens to the run of April.
#[derive(Clone, Copy, PartialEq)]
enum TheNext {
    Comes,
    LeavesThemOut,
    DoesNotCome,
    IsPaused,
}

/// Sold after the run of March, and over on the twentieth. No run ever had these days, and they are listed as soon as the last
/// one is known.
async fn is_sold_after_the_run_and_gone(next: TheNext) -> Result<()> {
    let mut w = if next == TheNext::IsPaused {
        World::that_bills_by_itself(3).await?
    } else {
        let mut w = World::open(vec![Member::card(); 3]).await?;
        w.bill().await?;
        w
    };
    let days = 21 - i64::from(w.today()?.day());
    let these = plain::part(PRICE, days, 31);
    w.buys_one_more_until(1, "2031-03-20").await?;
    w.only_this_waits(1, MARCH, these).await?;
    if next == TheNext::IsPaused {
        w.is_paused().await?;
        // For April and for May.
        causes("The day of this month has passed, and no billing run has billed it", 2)?;
    }
    until_month(&mut w, 4).await?;
    match next {
        TheNext::Comes => {
            w.bill().await?;
            w.rest().await?;
            nothing_waits(&w).await?;
            w.has_paid_exactly(1, 2 * PRICE + these).await?;
        }
        TheNext::LeavesThemOut => w.leaves_out(&[1]).await?,
        TheNext::DoesNotCome => {}
        TheNext::IsPaused => w.nothing_starts().await?,
    }
    until_month(&mut w, 5).await?;
    w.bill().await?;
    w.rest().await?;
    w.is_billed_or_listed(1, 3 * PRICE + these).await?;
    w.owes_more(1, these);
    w.proven().await
}

#[tokio::test]
async fn a_few_days_sold_after_the_run_are_billed_by_the_next_one() -> Result<()> {
    is_sold_after_the_run_and_gone(TheNext::Comes).await
}

#[tokio::test]
async fn a_few_days_sold_after_the_run_are_not_lost_when_the_next_one_leaves_them_out() -> Result<()> {
    is_sold_after_the_run_and_gone(TheNext::LeavesThemOut).await
}

#[tokio::test]
async fn a_few_days_sold_after_the_run_are_not_lost_when_no_other_comes() -> Result<()> {
    is_sold_after_the_run_and_gone(TheNext::DoesNotCome).await
}

#[tokio::test]
async fn a_few_days_sold_after_the_run_are_not_lost_when_billing_is_paused() -> Result<()> {
    is_sold_after_the_run_and_gone(TheNext::IsPaused).await
}

/// Harbor billed ten days of April, the member stays, and the club goes back to the system from before.
#[tokio::test]
async fn open_days_stay_on_the_list_when_the_club_goes_back() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    last_day(&w, "2031-04-10").await?;
    w.harbor_run().await?;
    w.last_day(1, None).await?;
    let ten = plain::part(PRICE, 10, 30);
    w.only_this_waits(1, APRIL, PRICE - ten).await?;
    w.give_back().await?;
    let billed = w.billed_in_all(w.account(1)).await?;
    ensure!(billed == ten, "ten days of April were billed here, and the bills come to {billed}");
    w.only_this_waits(1, APRIL, PRICE - ten).await.context("after the club went back")?;
    w.holds().await
}

/// Nobody is billed in this run, and it gives back what a last day in the month left over.
async fn a_run_gives_back(w: &mut World) -> Result<()> {
    let run = w.approved_preview().await?;
    w.act(&run, serde_json::json!({ "action": "start" })).await?;
    w.finished(&run).await?;
    w.deliver().await.map(drop)
}

/// A run gave twenty days of April back, the member stays, and the club goes back before another run comes. No run of Harbor bills
/// them again then, so a person has to see them.
#[tokio::test]
async fn days_that_were_given_back_are_on_the_list_when_the_club_goes_back() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.harbor_run().await?;
    last_day(&w, "2031-04-10").await?;
    w.until("2031-04-03", true).await?;
    a_run_gives_back(&mut w).await?;
    let ten = plain::part(PRICE, 10, 30);
    let billed = w.billed_in_all(w.account(1)).await?;
    ensure!(billed == ten, "a run gave twenty days back, and {billed} is billed");
    w.last_day(1, None).await?;
    w.give_back().await?;
    only_these_days_wait(&w, ["2031-04-11", "2031-04-30"], ten, PRICE).await
}

/// All days of April but the first five are given back. The member is still there and stays until the tenth, so only five days are owed again.
#[tokio::test]
async fn a_few_of_the_days_given_back_are_on_the_list_once_when_the_club_goes_back() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.harbor_run().await?;
    last_day(&w, "2031-04-05").await?;
    w.until("2031-04-03", true).await?;
    a_run_gives_back(&mut w).await?;
    let five = plain::part(PRICE, 5, 30);
    let billed = w.billed_in_all(w.account(1)).await?;
    ensure!(billed == five, "a run gave 25 days back, and {billed} is billed");
    last_day(&w, "2031-04-10").await?;
    w.give_back().await?;
    only_these_days_wait(&w, ["2031-04-06", "2031-04-10"], five, plain::part(PRICE, 10, 30)).await
}

/// The list has one line with exactly the days that no bill has any more. What is still billed is not on it.
async fn only_these_days_wait(w: &World, [from, to]: [&str; 2], still_billed: i64, owed: i64) -> Result<()> {
    let billed = w.billed_in_all(w.account(1)).await?;
    ensure!(billed == still_billed, "{still_billed} is still billed after the club went back, and the bills come to {billed}");
    let all = w.not_billed().await?;
    ensure!(!all.is_empty(), "ON NO LIST AND ON NO BILL: {from} to {to} is owed, and the list is empty");
    let [one] = all.as_slice() else { anyhow::bail!("only {from} to {to} is owed, and the list has {} lines: {all:?}", all.len()) };
    let days = (one.days.0.as_str(), one.days.1.as_str());
    ensure!(one.whose == 1 && days == (from, to), "{from} to {to} is owed, and the list says {one:?}");
    ensure!((billed + one.amount - owed).abs() <= 1, "{owed} is owed for April, {billed} is billed, and {} is on the list", one.amount);
    Ok(())
}

/// The run of April takes the days that are on the list, and a person decides about them at that very moment.
async fn at_the_same_moment(what: Decides, the_run_first: bool) -> Result<()> {
    let mut w = ten_days_are(true).await?;
    w.last_day(1, None).await?;
    until_month(&mut w, 4).await?;
    let rest = w.only_this_waits(1, MARCH, THE_REST).await?;
    let run = w.preview().await?;
    let start = async || w.act(&run, serde_json::json!({ "action": "start" })).await;
    let said = if the_run_first {
        let hold = w.hold(Saving::Bill).await?;
        start().await?;
        w.who_waits(Saving::Bill).await?;
        let let_go = async {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            hold.let_go().await
        };
        tokio::try_join!(w.decides(FINANCE, what, &rest), let_go)?.0
    } else {
        w.decides_while(Saving::Decision, what, &rest, start()).await?
    };
    let went = said.went()?;
    eprintln!("a person decided {what:?}, the run came first: {the_run_first}, and they were answered {}: {}", said.status, said.body);
    w.is_taken_up_again(&run).await?;
    w.finished(&run).await?;
    let let_go = went && what == Decides::ToLetItGo;
    if let_go {
        w.is_let_go(&rest);
    }
    let owes = 2 * PRICE - if let_go { THE_REST } else { 0 };
    let (billed, open) = (w.billed_in_all(w.account(1)).await?, w.waits_in_all(1).await?);
    ensure!(billed <= owes, "BOTH OF THEM: {owes} is owed for two months, and {billed} is billed");
    ensure!(billed + open == owes, "{owes} is owed for two months, {billed} is billed, and the list has {:?}", w.waits_for(1).await?);
    if went && !let_go {
        w.pays_what_is_open(1).await?;
    }
    // Whoever the run passed over because a person came first is billed for April by another one.
    w.days(1).await?;
    w.bill().await?;
    w.rest().await?;
    nothing_waits(&w).await?;
    w.has_paid_exactly(1, owes).await?;
    w.proven().await
}

#[tokio::test]
async fn a_person_and_then_the_next_run_bill_the_open_days_at_once() -> Result<()> {
    at_the_same_moment(Decides::ToBill, false).await
}

#[tokio::test]
async fn the_next_run_and_then_a_person_bill_the_open_days_at_once() -> Result<()> {
    at_the_same_moment(Decides::ToBill, true).await
}

#[tokio::test]
async fn the_open_days_are_let_go_and_then_the_next_run_comes_at_once() -> Result<()> {
    at_the_same_moment(Decides::ToLetItGo, false).await
}
