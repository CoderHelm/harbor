//! Stories of a month that nobody was billed for. It waits until a person bills it, once, or lets it go for good, and no
//! run ever does the one after a person did the other.

use std::time::Duration;

use anyhow::{Result, ensure};
use chrono::Datelike;
use harbor_proof::beside::Stop;
use harbor_proof::stopped::Saving;
use harbor_proof::unbilled::{Decides, Unbilled};
use harbor_proof::world::{FINANCE, MANAGER, Member, World};
use serde_json::json;

const MARCH: &str = "2031-03-01";
const APRIL: &str = "2031-04-01";

/// Nobody does anything until the first day of this month.
async fn until_month(w: &mut World, month: u32) -> Result<()> {
    while w.today()?.month() < month {
        w.days(1).await?;
    }
    Ok(())
}

/// March of the second member, while a run can still bill it, or once the bills of April and May have passed over it.
async fn march_waits(passed_over: bool) -> Result<(World, Unbilled)> {
    let mut w = World::with_one_left_out().await?;
    if passed_over {
        until_month(&mut w, 5).await?;
        w.bill().await?;
        w.paid_months([3, 2, 3]).await?;
    }
    let march = w.only_waits(1, MARCH).await?;
    w.holds().await?;
    Ok((w, march))
}

async fn is_billed_once_by_a_person(passed_over: bool) -> Result<()> {
    let (mut w, march) = march_waits(passed_over).await?;
    let bills = w.bills_of(1).await?;
    let wrong = Unbilled { amount: march.amount - 100, ..march.clone() };
    let said = w.decides(FINANCE, Decides::ToBill, &wrong).await?;
    ensure!(said.status == 409, "somebody billed another amount than the list shows: {} {}", said.status, said.body);
    ensure!(w.bills_of(1).await? == bills, "a bill was made for an amount that was refused");

    // Two people press at once, and one of them presses again because the answer did not come.
    let key = uuid::Uuid::new_v4().to_string();
    let (one, other) = tokio::try_join!(w.decides_once(FINANCE, Decides::ToBill, &march, &key), w.decides(MANAGER, Decides::ToBill, &march))?;
    let again = w.decides_once(FINANCE, Decides::ToBill, &march, &key).await?;
    let mut both = [one.status, other.status];
    both.sort_unstable();
    ensure!(both == [201, 409], "two people billed the same month: {} {}, {} {}", one.status, one.body, other.status, other.body);
    ensure!(again.status == one.status, "the same press was answered {} and then {}: {}", one.status, again.status, again.body);
    ensure!(w.bills_of(1).await? == bills + 1, "BILLED AGAIN: {} bills for one month", w.bills_of(1).await? - bills);
    ensure!(w.not_billed().await?.is_empty(), "the month is billed, and the list still has it");
    let before = if passed_over { 3 } else { 1 };
    w.paid_months([before, before - 1, before]).await?;

    w.is_charged_at_the_desk(1).await?;
    w.paid_months([before; 3]).await?;
    let next = w.today()?.month() + 1;
    until_month(&mut w, next).await?;
    w.bill().await?;
    w.paid_months([before + 1; 3]).await?;
    for what in [Decides::ToBill, Decides::ToLetItGo] {
        let late = w.decides(FINANCE, what, &march).await?;
        ensure!(late.status == 409, "a month that is billed was decided about again, {what:?}: {} {}", late.status, late.body);
    }
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the list says something else");
    w.rest().await?;
    w.paid_months([before + 1; 3]).await?;
    w.proven().await
}

#[tokio::test]
async fn a_month_left_out_is_billed_once_by_a_person_and_not_by_the_next_run() -> Result<()> {
    is_billed_once_by_a_person(false).await
}

/// No run looks back that far, so without a person it would never be billed.
#[tokio::test]
async fn a_month_that_later_bills_passed_over_is_billed_once_by_a_person() -> Result<()> {
    is_billed_once_by_a_person(true).await
}

async fn is_never_billed_once_it_is_let_go(passed_over: bool) -> Result<()> {
    let (mut w, march) = march_waits(passed_over).await?;
    let bills = w.bills_of(1).await?;
    w.decides(FINANCE, Decides::ToLetItGo, &march).await?.done()?;
    w.is_let_go(&march);
    ensure!(w.not_billed().await?.is_empty(), "somebody decided, and the list still has it");
    let said = w.decides(MANAGER, Decides::ToBill, &march).await?;
    ensure!(said.status == 409, "a month that was let go was billed by a person: {} {}", said.status, said.body);
    let before = if passed_over { 3 } else { 1 };
    // The same month is worked out once more while that is still possible, and then the next one, which looks one month back.
    if !passed_over {
        w.bill().await?;
    }
    w.paid_months([before, before - 1, before]).await?;
    ensure!(w.bills_of(1).await? == bills, "BILLED ALTHOUGH IT WAS LET GO");
    let next = w.today()?.month() + 1;
    until_month(&mut w, next).await?;
    w.bill().await?;
    w.rest().await?;
    w.paid_months([before + 1, before, before + 1]).await?;
    ensure!(w.not_billed().await?.is_empty(), "somebody decided, and the list has it again");
    w.proven().await
}

#[tokio::test]
async fn a_month_left_out_and_let_go_is_never_billed() -> Result<()> {
    is_never_billed_once_it_is_let_go(false).await
}

#[tokio::test]
async fn a_month_passed_over_and_let_go_is_never_billed() -> Result<()> {
    is_never_billed_once_it_is_let_go(true).await
}

/// A run can still bill the month, and a person decides about it at that very moment. One of the two does it.
async fn at_the_same_moment(what: Decides, the_run_first: bool) -> Result<()> {
    let (mut w, march) = march_waits(false).await?;
    // A card is not charged for two runs on one day.
    w.days(1).await?;
    let run = w.preview().await?;
    let start = async || w.act(&run, json!({ "action": "start" })).await;
    let said = if the_run_first {
        let hold = w.hold(Saving::Bill).await?;
        start().await?;
        w.who_waits(Saving::Bill).await?;
        let let_go = async {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            hold.let_go().await
        };
        tokio::try_join!(w.decides(FINANCE, what, &march), let_go)?.0
    } else {
        w.decides_while(Saving::Decision, what, &march, start()).await?
    };
    let went = said.went()?;
    eprintln!("a person decided {what:?}, the run came first: {the_run_first}, and they were answered {}: {}", said.status, said.body);
    w.is_taken_up_again(&run).await?;
    w.finished(&run).await?;
    let bills = w.bills_of(1).await?;
    if went && what == Decides::ToLetItGo {
        w.is_let_go(&march);
        ensure!(bills == 0, "BILLED ALTHOUGH IT WAS LET GO at that moment");
        w.paid_months([1, 0, 1]).await?;
    } else {
        ensure!(bills == 1, "one month at the same moment came to {bills} bills, and the person was answered {}: {}", said.status, said.body);
        if went {
            w.is_charged_at_the_desk(1).await?;
        }
        w.paid_months([1, 1, 1]).await?;
    }
    ensure!(w.not_billed().await?.is_empty(), "it was decided, and the list still has it");
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    let let_go = went && what == Decides::ToLetItGo;
    w.paid_months([2, if let_go { 1 } else { 2 }, 2]).await?;
    w.proven().await
}

#[tokio::test]
async fn a_person_and_then_a_run_bill_the_same_month_at_once() -> Result<()> {
    at_the_same_moment(Decides::ToBill, false).await
}

#[tokio::test]
async fn a_run_and_then_a_person_bill_the_same_month_at_once() -> Result<()> {
    at_the_same_moment(Decides::ToBill, true).await
}

#[tokio::test]
async fn a_month_is_let_go_and_then_a_run_comes_at_once() -> Result<()> {
    at_the_same_moment(Decides::ToLetItGo, false).await
}

#[tokio::test]
async fn a_month_is_let_go_while_a_run_bills_it() -> Result<()> {
    at_the_same_moment(Decides::ToLetItGo, true).await
}

#[tokio::test]
async fn a_key_decides_about_no_month() -> Result<()> {
    for passed_over in [false, true] {
        let (w, march) = march_waits(passed_over).await?;
        let bills = w.bills_of(1).await?;
        w.a_key_may_not_decide(&march).await?;
        ensure!(w.bills_of(1).await? == bills, "a key was refused, and there is a bill");
        ensure!(w.only_waits(1, MARCH).await? == march, "a key was refused, and the list has changed");
        w.proven().await?;
    }
    Ok(())
}

/// The old system billed March for both, and goes on with the second. Harbor has the first since then and bills nobody for two
/// months, so its run of June passes over April. That one alone is Harbor's to show.
#[tokio::test]
async fn days_that_another_system_billed_are_never_on_the_list() -> Result<()> {
    another_system_was_here(false).await
}

/// The list has forgotten April, which is before the first bill Harbor made. The night brings it back, and nothing of what the
/// old system billed.
#[tokio::test]
async fn the_night_lists_what_harbor_missed_and_nothing_of_another_system() -> Result<()> {
    another_system_was_here(true).await
}

/// Harbor took the first member over in March, and nobody was billed before June. The list forgets April before the night and once more
/// after it. First the night brings it back, and then the look after the run of July, which bills July alone.
#[tokio::test]
async fn a_month_before_the_first_run_is_back_after_the_night_and_after_the_next_run() -> Result<()> {
    let (mut w, april) = april_waits_beside_another_system().await?;
    ensure!(w.the_list_loses_everything().await? == 1, "one month waited");
    w.until_three_at_night().await?;
    ensure!(w.only_waits(0, APRIL).await? == april, "the month came back at night as another one");
    w.until("2031-07-02", true).await?;
    w.old_run().await?;
    w.deliver().await?;
    w.follow().await?;
    ensure!(w.the_list_loses_everything().await? == 1, "one month waited after the night");
    w.harbor_run().await?;
    w.quiet().await?;
    // The look comes after the run, so it can end a moment later. No clock moves here, so no night does this work.
    for _ in 0..100 {
        if !w.not_billed().await?.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    ensure!(w.only_waits(0, APRIL).await? == april, "the month came back after the run as another one");
    w.decides(FINANCE, Decides::ToBill, &april).await?.done()?;
    w.is_charged_at_the_desk(0).await?;
    w.until_three_at_night().await?;
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the list has {:?}", w.not_billed().await?);
    w.rest().await?;
    w.proven().await
}

/// One member is with Harbor since March and has no bill for April, which waits on the list. The other stays with the old system.
async fn april_waits_beside_another_system() -> Result<(World, Unbilled)> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    ensure!(w.not_billed().await?.is_empty(), "the old system bills everybody, and the list has {:?}", w.not_billed().await?);
    w.hand_over(Some(&[0]), Stop::Really).await?;
    for day in ["2031-04-02", "2031-05-02", "2031-06-02"] {
        w.until(day, true).await?;
        w.old_run().await?;
        w.deliver().await?;
        w.follow().await?;
        let theirs = |u: &Unbilled| u.whose == 1 || u.month.as_str() < APRIL;
        let all = w.not_billed().await?;
        ensure!(!all.iter().any(theirs), "the old system billed these, and the list has them: {all:?}");
    }
    w.harbor_run().await?;
    let april = w.only_waits(0, APRIL).await?;
    Ok((w, april))
}

async fn another_system_was_here(the_list_forgets: bool) -> Result<()> {
    let (mut w, april) = april_waits_beside_another_system().await?;
    if the_list_forgets {
        ensure!(w.the_list_loses_everything().await? == 1, "one month waited");
        w.until_three_at_night().await?;
        ensure!(w.only_waits(0, APRIL).await? == april, "the month came back as another one");
    }
    w.decides(FINANCE, Decides::ToBill, &april).await?.done()?;
    w.is_charged_at_the_desk(0).await?;
    if the_list_forgets {
        w.until_three_at_night().await?;
    }
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the list has {:?}", w.not_billed().await?);
    w.rest().await?;
    w.proven().await
}
