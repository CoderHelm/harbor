//! Stories of months that no run took, and of a person who decides about many members at once. Every day of a membership is on
//! a bill, given up or on the list, and each member is billed once, whoever comes at the same moment.

use anyhow::{Result, bail, ensure};
use chrono::Datelike;
use harbor_proof::settled::EXTRA;
use harbor_proof::stopped::Saving;
use harbor_proof::unbilled::{Decides, Unbilled};
use harbor_proof::world::{FINANCE, MANAGER, Member, PRICE, World};
use serde_json::json;

const MARCH: &str = "2031-03-01";
const APRIL: &str = "2031-04-01";

async fn until_month(w: &mut World, month: u32) -> Result<()> {
    while w.today()?.month() < month {
        w.days(1).await?;
    }
    Ok(())
}

/// Four members, and the run of March left three of them out.
async fn three_wait() -> Result<(World, Vec<Unbilled>)> {
    let mut w = World::open(vec![Member::card(); 4]).await?;
    w.leaves_out(&[0, 1, 2]).await?;
    let all = w.not_billed().await?;
    ensure!(
        all.len() == 3 && all.iter().all(|u| u.month == MARCH && u.amount == PRICE && u.whose < 3),
        "March of three members is open, and the list says {all:?}"
    );
    Ok((w, all))
}

/// Each of the three has one bill for March and nobody was charged for it. They pay, and April is billed to all four.
async fn each_was_billed_once(w: World) -> Result<()> {
    for n in 0..3 {
        let bills = w.bills_of(n).await?;
        ensure!(bills == 1, "BILLED {bills} TIMES: a person billed March for Ada{n} once");
        ensure!(w.took(n).await? == 0, "billing a missed month charges nobody, and {} was taken from Ada{n}", w.took(n).await?);
    }
    ensure!(w.not_billed().await?.is_empty(), "March is billed, and the list still has {:?}", w.not_billed().await?);
    for n in 0..3 {
        w.pays_what_is_open(n).await?;
    }
    april_is_billed(w, [2; 4]).await
}

async fn april_is_billed(mut w: World, months: [i64; 4]) -> Result<()> {
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    w.paid_months(months).await?;
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed or was let go, and the list has {:?}", w.not_billed().await?);
    w.proven().await
}

#[tokio::test]
async fn many_are_billed_once_when_two_people_press_at_once() -> Result<()> {
    let (w, all) = three_wait().await?;
    let (one, other) = (w.looks_at_many(FINANCE, Decides::ToBill, &all).await?, w.looks_at_many(MANAGER, Decides::ToBill, &all).await?);
    ensure!((one.count, one.can, other.can) == (3, 3, 3), "three can be billed, and the look says {one:?} and {other:?}");
    ensure!(w.bills_of(0).await? == 0, "somebody only looked, and there is a bill");
    let (first, second) =
        tokio::try_join!(w.decides_for_many(FINANCE, Decides::ToBill, &all, &one), w.decides_for_many(MANAGER, Decides::ToBill, &all, &other))?;
    eprintln!("two people pressed for the same three, and were answered {} and {}", first.status, second.status);
    let mut done = 0;
    for (who, said) in [(FINANCE, first), (MANAGER, second)] {
        if said.status != 409 {
            done += w.many_are_done(who, &said).await?.0;
        }
    }
    ensure!(done == 3, "three were billed by the two of them, and their work says {done}");
    each_was_billed_once(w).await
}

#[tokio::test]
async fn one_whose_amount_has_changed_is_left_out_and_the_others_are_billed() -> Result<()> {
    let (w, all) = three_wait().await?;
    let mut these = all.clone();
    these[0].amount -= 100;
    let look = w.looks_at_many(FINANCE, Decides::ToBill, &these).await?;
    ensure!(
        (look.count, look.can) == (3, 2) && look.cannot == [("changed".to_string(), 1)],
        "one amount is not what the list says, and the look says {look:?}"
    );
    let said = w.decides_for_many(FINANCE, Decides::ToBill, &these, &look).await?;
    ensure!(w.many_are_done(FINANCE, &said).await? == (2, 0), "two of the three were to be billed");
    // The mark of one look is good for one press.
    let again = w.decides_for_many(FINANCE, Decides::ToBill, &these, &look).await?;
    ensure!(again.status == 409, "one look was used for two presses: {} {}", again.status, again.body);
    let open = w.only_this_waits(all[0].whose, MARCH, PRICE).await?;
    w.decides(FINANCE, Decides::ToBill, &open).await?.done()?;
    each_was_billed_once(w).await
}

/// The power goes while the first of them is being written down, and nobody had an answer. The regular work goes on with all three.
#[tokio::test]
async fn many_are_billed_once_when_the_power_was_cut() -> Result<()> {
    let (mut w, all) = three_wait().await?;
    let look = w.looks_at_many(FINANCE, Decides::ToBill, &all).await?;
    let hold = w.hold(Saving::Decision).await?;
    tokio::select! {
        said = w.decides_for_many(FINANCE, Decides::ToBill, &all, &look) => bail!("they had an answer before anything could be saved: {:?}", said?.body),
        waits = w.who_waits(Saving::Decision) => drop(waits?),
    }
    w.power_cut().await?;
    hold.let_go().await?;
    w.start().await?;
    ensure!(w.the_newest_work_goes_on().await? == (3, 0), "all three were to be billed once Harbor was back");
    each_was_billed_once(w).await
}

/// The run of the same month comes at the moment when a person bills three that it would bill as well.
#[tokio::test]
async fn many_are_billed_once_when_a_run_comes_at_once() -> Result<()> {
    let (mut w, all) = three_wait().await?;
    // A card is not charged for two runs on one day.
    w.days(1).await?;
    let look = w.looks_at_many(FINANCE, Decides::ToBill, &all).await?;
    let run = w.preview().await?;
    let hold = w.hold(Saving::Decision).await?;
    let meanwhile = async {
        w.who_waits(Saving::Decision).await?;
        w.act(&run, json!({ "action": "start" })).await?;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        hold.let_go().await
    };
    let said = tokio::try_join!(w.decides_for_many(FINANCE, Decides::ToBill, &all, &look), meanwhile)?.0;
    let (done, not) = w.many_are_done(FINANCE, &said).await?;
    eprintln!("a run came at the same moment, and the person billed {done} of the three and not {not}");
    w.is_taken_up_again(&run).await?;
    w.finished(&run).await?;
    for n in 0..3 {
        ensure!(w.bills_of(n).await? == 1, "one month at the same moment came to {} bills for Ada{n}", w.bills_of(n).await?);
        w.pays_what_is_open(n).await?;
    }
    w.paid_months([1; 4]).await?;
    april_is_billed(w, [2; 4]).await
}

/// A colleague may let go of 300.00 and no more. Each month is less than that, and three of them are more. Two presses at the
/// same moment do not get past it either, and the next day it begins anew.
#[tokio::test]
async fn small_amounts_that_one_person_lets_go_in_a_day_count_together() -> Result<()> {
    let (mut w, all) = three_wait().await?;
    w.limits_what_is_let_go(30_000).await?;
    let who = w.a_colleague_who_may(&["billing.read", "billing.write"]).await?;
    let look = w.a_colleague_looks_at_many(&who, Decides::ToLetItGo, &all).await?;
    ensure!(
        look.can == 0 && look.cannot == [("limit".to_string(), 3)] && look.mark.is_none(),
        "three months are more than they may let go, and the look says {look:?}"
    );
    w.a_colleague_decides(&who, Decides::ToLetItGo, &all[0]).await?.done()?;
    w.is_let_go(&all[0]);
    let (one, other) = tokio::try_join!(w.a_colleague_decides(&who, Decides::ToLetItGo, &all[1]), w.a_colleague_decides(&who, Decides::ToLetItGo, &all[2]))?;
    let mut both = [one.status, other.status];
    both.sort_unstable();
    ensure!(
        both == [200, 403],
        "MORE THAN THEY MAY: 300.00 a day, and 387.00 was let go by one person: {} {}, {} {}",
        one.status,
        one.body,
        other.status,
        other.body
    );
    let (gone, left) = if one.status == 200 { (1, 2) } else { (2, 1) };
    w.is_let_go(&all[gone]);
    w.only_this_waits(all[left].whose, MARCH, PRICE).await?;
    w.days(1).await?;
    let who = w.the_colleague_is_back().await?;
    w.a_colleague_decides(&who, Decides::ToLetItGo, &all[left]).await?.done()?;
    w.is_let_go(&all[left]);
    april_is_billed(w, [1, 1, 1, 2]).await
}

#[tokio::test]
async fn a_key_decides_for_nobody_however_many_there_are() -> Result<()> {
    let (w, all) = three_wait().await?;
    w.a_key_may_not_decide_for_many(&all).await?;
    ensure!(w.bills_of(0).await? == 0 && w.not_billed().await? == all, "a key was refused, and something has changed");
    w.proven().await
}

/// March of the second member, once the bills of April and May have passed over it.
async fn march_was_passed_over() -> Result<(World, Unbilled)> {
    let mut w = World::with_one_left_out().await?;
    until_month(&mut w, 5).await?;
    w.bill().await?;
    let march = w.only_waits(1, MARCH).await?;
    Ok((w, march))
}

/// April of the second member, between the bill of March and the one of May and June, and no run reaches it any more.
async fn april_was_passed_over() -> Result<(World, Unbilled)> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    until_month(&mut w, 4).await?;
    w.leaves_out(&[1]).await?;
    until_month(&mut w, 6).await?;
    w.bill().await?;
    let april = w.only_waits(1, APRIL).await?;
    Ok((w, april))
}

/// Something went wrong, and the list has forgotten a month between two bills. The next night puts it back, once.
#[tokio::test]
async fn a_month_between_two_bills_is_back_on_the_list_after_the_night() -> Result<()> {
    let (w, april) = april_was_passed_over().await?;
    ensure!(w.the_list_loses_everything().await? == 1, "one month waited");
    ensure!(w.not_billed().await?.is_empty(), "the list has forgotten the month, and still says {:?}", w.not_billed().await?);
    for _ in 0..2 {
        w.until_three_at_night().await?;
        ensure!(w.only_this_waits(1, APRIL, PRICE).await? == april, "the month came back as another one");
    }
    w.is_billed_and_paid(&april).await?;
    w.until_three_at_night().await?;
    ensure!(w.not_billed().await?.is_empty(), "the month is billed, and the night listed it again: {:?}", w.not_billed().await?);
    w.paid_months([4; 3]).await?;
    w.proven().await
}

/// The same with the first month of a member, which is before the first bill they got.
#[tokio::test]
async fn a_month_that_fell_off_the_list_is_back_after_the_night() -> Result<()> {
    let (w, march) = march_was_passed_over().await?;
    ensure!(w.the_list_loses_everything().await? == 1, "one month waited");
    ensure!(w.not_billed().await?.is_empty(), "the list has forgotten the month, and still says {:?}", w.not_billed().await?);
    for _ in 0..2 {
        w.until_three_at_night().await?;
        ensure!(w.only_this_waits(1, MARCH, PRICE).await? == march, "the month came back as another one");
    }
    w.is_billed_and_paid(&march).await?;
    w.until_three_at_night().await?;
    ensure!(w.not_billed().await?.is_empty(), "the month is billed, and the night listed it again: {:?}", w.not_billed().await?);
    w.paid_months([3, 3, 3]).await?;
    w.proven().await
}

#[tokio::test]
async fn a_month_that_was_let_go_does_not_come_back_at_night() -> Result<()> {
    let (w, april) = april_was_passed_over().await?;
    stays_let_go(w, &april, [4, 3, 4]).await
}

#[tokio::test]
async fn a_first_month_that_was_let_go_does_not_come_back_at_night() -> Result<()> {
    let (w, march) = march_was_passed_over().await?;
    stays_let_go(w, &march, [3, 2, 3]).await
}

async fn stays_let_go(mut w: World, about: &Unbilled, paid: [i64; 3]) -> Result<()> {
    w.decides(FINANCE, Decides::ToLetItGo, about).await?.done()?;
    w.is_let_go(about);
    for _ in 0..2 {
        w.until_three_at_night().await?;
        ensure!(w.not_billed().await?.is_empty(), "somebody decided, and the night listed it again: {:?}", w.not_billed().await?);
    }
    w.paid_months(paid).await?;
    w.proven().await
}

/// The old system has billed the plan of one member until the end of August. The desk sells them an extra on the first of April, when
/// the month is billed already, and no run comes before June. That one bills May and June, so April of the extra is all that is open.
async fn april_of_an_extra_was_passed_over() -> Result<(World, Unbilled)> {
    let mut w = World::open(vec![Member::card(), Member::billed_ahead(), Member::card()]).await?;
    // From March to June they owe three months of the extra and none of the plan.
    w.owes_more(1, 3 * EXTRA - 4 * PRICE);
    w.bill().await?;
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.changes(1, json!({ "kind": "add_addon", "name": "Locker", "price_minor": EXTRA, "cadence": "monthly", "until": null, "while_frozen": false })).await?;
    until_month(&mut w, 6).await?;
    w.bill().await?;
    let april = w.only_this_waits(1, APRIL, EXTRA).await?;
    Ok((w, april))
}

/// The list has forgotten that month of the extra. The night brings it back once, at the price of the extra, and bills nobody.
async fn the_extra_is_found_at_night(what: Decides) -> Result<()> {
    let (mut w, april) = april_of_an_extra_was_passed_over().await?;
    ensure!(w.the_list_loses_everything().await? == 1, "one month of an extra waited");
    ensure!(w.not_billed().await?.is_empty(), "the list has forgotten the extra, and still says {:?}", w.not_billed().await?);
    for _ in 0..2 {
        w.until_three_at_night().await?;
        ensure!(w.only_this_waits(1, APRIL, EXTRA).await? == april, "the month of the extra came back as another one");
    }
    let (bills, took) = (w.bills_of(1).await?, w.took(1).await?);
    ensure!((bills, took) == (1, 2 * EXTRA), "the night bills nobody, and Ada1 has {bills} bills and paid {took}");
    if matches!(what, Decides::ToBill) {
        w.is_billed_and_paid(&april).await?;
    } else {
        w.decides(FINANCE, what, &april).await?.done()?;
        w.is_let_go(&april);
    }
    for _ in 0..2 {
        w.until_three_at_night().await?;
        ensure!(w.not_billed().await?.is_empty(), "somebody decided about the extra, and the night listed it again: {:?}", w.not_billed().await?);
    }
    w.proven().await
}

#[tokio::test]
async fn a_lost_extra_is_found_at_night_and_billed_once() -> Result<()> {
    the_extra_is_found_at_night(Decides::ToBill).await
}

#[tokio::test]
async fn a_lost_extra_is_found_at_night_and_stays_let_go() -> Result<()> {
    the_extra_is_found_at_night(Decides::ToLetItGo).await
}

/// Nobody bills April and May. One member is gone since the twentieth of April, so no bill of theirs comes that could find it.
#[tokio::test]
async fn whoever_left_in_a_month_without_a_run_is_on_the_list_and_billed_once() -> Result<()> {
    const TWENTY_DAYS: i64 = PRICE * 20 / 30;
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    until_month(&mut w, 4).await?;
    w.last_day(1, Some("2031-04-20".parse()?)).await?;
    until_month(&mut w, 6).await?;
    // Of April, May and June they owe these days alone.
    w.owes_more(1, TWENTY_DAYS - 3 * PRICE);
    w.bill().await?;
    w.an_hour_goes_by().await?;
    let gone = w.waits_for(1).await?;
    ensure!(
        matches!(gone.as_slice(), [one] if one.month == APRIL && one.amount == TWENTY_DAYS),
        "ON NO LIST AND ON NO BILL: Ada1 owes {TWENTY_DAYS} for twenty days of April, and the list says {gone:?}"
    );
    for (n, owes) in [(0, 4 * PRICE), (1, PRICE + TWENTY_DAYS), (2, 4 * PRICE)] {
        w.is_billed_or_listed(n, owes).await?;
    }
    w.until_three_at_night().await?;
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the night listed {:?}", w.not_billed().await?);
    w.rest().await?;
    w.proven().await
}
