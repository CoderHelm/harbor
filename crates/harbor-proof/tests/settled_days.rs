//! Stories of a month that a person decided about, and of a last day that moves afterwards. Exactly the days on a bill, or the
//! days that were let go, are settled, and no other day is.

use anyhow::{Result, ensure};
use chrono::{Datelike, NaiveDate};
use harbor_proof::places::{Club, Places};
use harbor_proof::settled::{EXTRA, lives};
use harbor_proof::unbilled::Decides;
use harbor_proof::world::{FINANCE, Member, PRICE, World};

const MARCH: &str = "2031-03-01";
const APRIL: &str = "2031-04-01";
/// The first ten of the 31 days of March, and the others.
const TEN_DAYS: i64 = 4_161;
const THE_REST: i64 = PRICE - TEN_DAYS;

fn day(text: &str) -> Result<Option<NaiveDate>> {
    Ok(Some(text.parse()?))
}

async fn until_month(w: &mut World, month: u32) -> Result<()> {
    while w.today()?.month() < month {
        w.days(1).await?;
    }
    Ok(())
}

/// Who sees to the days that are open again.
#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    APerson,
    TheNextRun,
}

/// April comes and is billed. Then the second has paid exactly this much, and the others both months.
async fn april_is_billed(mut w: World, the_second: i64) -> Result<()> {
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the list has {:?}", w.not_billed().await?);
    w.has_paid_exactly(1, the_second).await?;
    for n in [0, 2] {
        w.has_paid_exactly(n, 2 * PRICE).await?;
    }
    w.proven().await
}

/// Ten days are settled while the tenth is the last one, and then the member stays after all.
async fn stays_after_ten_days_were(billed: bool, by: By) -> Result<()> {
    let mut w = World::with_one_left_out().await?;
    w.last_day(1, day("2031-03-10")?).await?;
    let ten = w.only_this_waits(1, MARCH, TEN_DAYS).await?;
    if billed {
        w.is_billed_and_paid(&ten).await?
    } else {
        w.is_given_up(&ten).await?
    }
    ensure!(w.not_billed().await?.is_empty(), "the ten days are settled, and the list still has {:?}", w.not_billed().await?);

    // Earlier and back again changes nothing about days that are settled.
    if !billed {
        w.last_day(1, day("2031-03-08")?).await?;
        w.last_day(1, day("2031-03-10")?).await?;
        ensure!(w.not_billed().await?.is_empty(), "the days were let go, and the list has them again: {:?}", w.not_billed().await?);
    }
    w.last_day(1, None).await?;
    let rest = w.only_this_waits(1, MARCH, THE_REST).await?;
    w.holds().await?;
    if by == By::APerson {
        w.is_billed_and_paid(&rest).await?;
    }
    april_is_billed(w, if billed { 2 * PRICE } else { PRICE + THE_REST }).await
}

#[tokio::test]
async fn the_days_after_a_bill_by_hand_are_billed_once_by_a_person() -> Result<()> {
    stays_after_ten_days_were(true, By::APerson).await
}

#[tokio::test]
async fn the_days_after_a_bill_by_hand_are_billed_once_by_the_next_run() -> Result<()> {
    stays_after_ten_days_were(true, By::TheNextRun).await
}

#[tokio::test]
async fn the_days_after_those_that_were_let_go_are_billed_once_by_a_person() -> Result<()> {
    stays_after_ten_days_were(false, By::APerson).await
}

#[tokio::test]
async fn the_days_after_those_that_were_let_go_are_billed_once_by_the_next_run() -> Result<()> {
    stays_after_ten_days_were(false, By::TheNextRun).await
}

/// The whole month is billed by hand and paid, and then the tenth becomes the last day. A run gives the others back.
async fn the_others_are_given_back() -> Result<World> {
    let mut w = World::with_one_left_out().await?;
    let march = w.only_this_waits(1, MARCH, PRICE).await?;
    w.is_billed_and_paid(&march).await?;
    w.last_day(1, day("2031-03-10")?).await?;
    for _ in 0..2 {
        // The second run finds nothing left to give back.
        w.days(1).await?;
        w.bill().await?;
        let (billed, credit) = (w.billed_in_all(w.account(1)).await?, w.credit_of(1).await?);
        ensure!((billed, credit) == (TEN_DAYS, THE_REST), "ten days are owed, {billed} is billed, and {credit} was given back");
    }
    Ok(w)
}

#[tokio::test]
async fn whoever_leaves_after_a_bill_by_hand_gets_the_other_days_back_once() -> Result<()> {
    let mut w = the_others_are_given_back().await?;
    w.is_gone_after(1, THE_REST);
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    ensure!(w.took(1).await? == PRICE && w.credit_of(1).await? == THE_REST, "nothing more is owed, and nothing more is given back");
    for n in [0, 2] {
        w.has_paid_exactly(n, 2 * PRICE).await?;
    }
    w.proven().await
}

#[tokio::test]
async fn days_that_were_given_back_after_a_bill_by_hand_are_billed_again_once() -> Result<()> {
    let w = the_others_are_given_back().await?;
    w.last_day(1, None).await?;
    april_is_billed(w, 2 * PRICE).await
}

/// Days were given back, and then the member stays ten of them longer and is gone for good.
async fn some_are_owed_again(april_has_a_run: bool) -> Result<()> {
    const TWENTY_DAYS: i64 = 8_323;
    let mut w = the_others_are_given_back().await?;
    w.last_day(1, day("2031-03-20")?).await?;
    if april_has_a_run {
        until_month(&mut w, 4).await?;
        w.bill().await?;
        w.rest().await?;
        let (billed, waits) = (w.billed_in_all(w.account(1)).await?, w.waits_in_all(1).await?);
        ensure!((billed - TWENTY_DAYS).abs() <= 1 && waits == 0, "twenty days are owed and a run came. {billed} is billed, and {waits} is on the list");
    }
    until_month(&mut w, 5).await?;
    w.bill().await?;
    w.rest().await?;
    let (billed, waits) = (w.billed_in_all(w.account(1)).await?, w.waits_in_all(1).await?);
    ensure!((billed + waits - TWENTY_DAYS).abs() <= 1, "twenty days are owed. {billed} is billed, and {waits} is on the list");
    // They paid the whole month at first, and what is left of it waits for a person to give it back.
    let (took, credit) = (w.took(1).await?, w.credit_of(1).await?);
    ensure!((took, credit) == (PRICE, PRICE - billed), "{took} was taken for {billed}, and {credit} of credit is left");
    Ok(())
}

#[tokio::test]
async fn whoever_was_given_days_back_and_leaves_later_pays_the_days_between_once() -> Result<()> {
    some_are_owed_again(true).await
}

#[tokio::test]
async fn whoever_was_given_days_back_and_leaves_later_owes_them_also_when_the_next_month_has_no_run() -> Result<()> {
    some_are_owed_again(false).await
}

/// Nobody bills April, so the run of May is the first that can bill them again.
#[tokio::test]
async fn days_that_were_given_back_are_billed_again_once_when_the_next_month_has_no_run() -> Result<()> {
    let mut w = the_others_are_given_back().await?;
    w.last_day(1, None).await?;
    until_month(&mut w, 5).await?;
    w.bill().await?;
    w.rest().await?;
    w.is_billed_or_listed(1, 3 * PRICE).await?;
    w.proven().await
}

/// Somebody was left out for two months, by a run for each or by one run for both. A person decides about the later month first,
/// and the earlier one still waits.
async fn the_earlier_month_waits(one_run: bool, later_is_billed: bool, by: By) -> Result<()> {
    let mut w = if one_run { World::open(vec![Member::card(); 3]).await? } else { World::with_one_left_out().await? };
    until_month(&mut w, 4).await?;
    w.leaves_out(&[1]).await?;
    let both = w.waits_for(1).await?;
    let [march, april] = both.as_slice() else { anyhow::bail!("two months are open, and the list has {both:?}") };
    ensure!((march.month.as_str(), april.month.as_str(), march.amount, april.amount) == (MARCH, APRIL, PRICE, PRICE), "two months are open: {both:?}");
    if later_is_billed {
        w.is_billed_and_paid(april).await?
    } else {
        w.is_given_up(april).await?
    }
    let march = w.only_this_waits(1, MARCH, PRICE).await?;
    w.holds().await?;
    if by == By::APerson {
        w.is_billed_and_paid(&march).await?;
        ensure!(w.not_billed().await?.is_empty(), "both months are settled, and the list has {:?}", w.not_billed().await?);
    }
    until_month(&mut w, 5).await?;
    w.bill().await?;
    w.rest().await?;
    if by == By::TheNextRun {
        // No run looks back that far, so it waits until a person comes.
        let march = w.only_this_waits(1, MARCH, PRICE).await?;
        w.is_billed_and_paid(&march).await?;
    }
    w.has_paid_exactly(1, if later_is_billed { 3 * PRICE } else { 2 * PRICE }).await?;
    w.proven().await
}

#[tokio::test]
async fn an_earlier_month_waits_after_a_later_one_was_billed_by_hand() -> Result<()> {
    the_earlier_month_waits(false, true, By::APerson).await
}

#[tokio::test]
async fn an_earlier_month_waits_after_a_later_one_was_let_go() -> Result<()> {
    the_earlier_month_waits(false, false, By::APerson).await
}

#[tokio::test]
async fn an_earlier_month_waits_also_when_a_run_passes_over_it() -> Result<()> {
    the_earlier_month_waits(false, true, By::TheNextRun).await
}

#[tokio::test]
async fn an_earlier_month_of_one_run_waits_after_the_later_one_was_billed_by_hand() -> Result<()> {
    the_earlier_month_waits(true, true, By::APerson).await
}

#[tokio::test]
async fn an_earlier_month_of_one_run_waits_after_the_later_one_was_let_go() -> Result<()> {
    the_earlier_month_waits(true, false, By::TheNextRun).await
}

/// The same with an extra that began on the third.
async fn an_extra_follows_the_last_day(by: By) -> Result<()> {
    let mut w = World::with_one_left_out().await?;
    let extra = w.takes_an_extra(1).await?;
    w.last_day(1, day("2031-03-10")?).await?;
    let some = w.waits_for(1).await?;
    let [some] = some.as_slice() else { anyhow::bail!("ten days are open, and the list has {some:?}") };
    ensure!(some.amount > TEN_DAYS && some.amount < TEN_DAYS + extra, "ten days with eight of the extra come to {some:?}");
    w.is_billed_and_paid(some).await?;
    w.last_day(1, None).await?;
    let rest = w.only_this_waits(1, MARCH, PRICE + extra - some.amount).await?;
    if by == By::APerson {
        w.is_billed_and_paid(&rest).await?;
    }
    april_is_billed(w, PRICE + extra + PRICE + EXTRA).await
}

#[tokio::test]
async fn the_days_of_an_extra_are_billed_once_by_a_person() -> Result<()> {
    an_extra_follows_the_last_day(By::APerson).await
}

#[tokio::test]
async fn the_days_of_an_extra_are_billed_once_by_the_next_run() -> Result<()> {
    an_extra_follows_the_last_day(By::TheNextRun).await
}

const PART: i64 = 5_000;

/// Two payers have the bill of one membership between them, and each pays their own part of all days, whatever happens on the way.
async fn two_pay_for_one(mut w: World, other: usize, whole: bool, by: By) -> Result<()> {
    // Where the other payer is a member too, their own month was left out as well.
    w.leaves_out(&[1, other]).await?;
    for own in w.waits_for(other).await? {
        w.decides(FINANCE, Decides::ToBill, &own).await?.done()?;
    }
    if !whole {
        w.last_day(1, day("2031-03-10")?).await?;
    }
    let first = w.only_this_waits(1, MARCH, if whole { PRICE } else { TEN_DAYS }).await?;
    w.decides(FINANCE, Decides::ToBill, &first).await?.done()?;
    if whole {
        w.pays_what_is_open(1).await?;
        w.pays_what_is_open(other).await?;
        w.last_day(1, day("2031-03-10")?).await?;
        w.days(1).await?;
        w.bill().await?;
        let billed = w.billed_in_all(w.account(1)).await? + w.billed_in_all(w.account(other)).await?;
        let own = if w.is_a_company(other) { 0 } else { PRICE };
        ensure!(billed == own + TEN_DAYS, "ten days are owed by the two of them, and {} is billed", billed - own);
        w.days(1).await?;
        w.last_day(1, None).await?;
        ensure!(w.not_billed().await?.is_empty(), "a run puts these days right, and the list has {:?}", w.not_billed().await?);
    } else {
        w.last_day(1, None).await?;
        let rest = w.only_this_waits(1, MARCH, THE_REST).await?;
        if by == By::APerson {
            w.decides(FINANCE, Decides::ToBill, &rest).await?.done()?;
        }
        w.pays_what_is_open(1).await?;
        w.pays_what_is_open(other).await?;
    }
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    // The parts of a month that was given back in between can come to a cent less for the one and a cent more for the other.
    let (one, two) = (w.billed_in_all(w.account(1)).await?, w.billed_in_all(w.account(other)).await?);
    let own = if w.is_a_company(other) { 0 } else { 2 * PRICE };
    ensure!(one + two == own + 2 * PRICE, "two months are owed by the two of them, and {} is billed", one + two - own);
    let off = two - own - 2 * PART;
    ensure!(off <= 0, "MORE THAN THEY AGREED TO: the other payer has {PART} of each month, and is billed {off} more for two");
    ensure!(off >= if whole { -2 } else { 0 }, "the other payer has {PART} of each month, and is billed {} less for two", -off);
    w.owes_more(1, -off);
    w.owes_more(other, off);
    w.has_paid_exactly(1, one).await?;
    w.has_paid_exactly(other, two).await?;
    w.proven().await
}

#[tokio::test]
async fn a_company_pays_its_part_of_the_days_a_person_billed_and_of_the_others() -> Result<()> {
    for by in [By::APerson, By::TheNextRun] {
        let mut w = World::open(vec![Member::card(); 3]).await?;
        let company = w.company_pays(1, PART, "visa").await?;
        two_pay_for_one(w, company, false, by).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_company_gets_its_part_back_and_pays_it_again_once() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let company = w.company_pays(1, PART, "visa").await?;
    two_pay_for_one(w, company, true, By::TheNextRun).await
}

#[tokio::test]
async fn another_member_pays_their_part_of_the_days_a_person_billed_and_of_the_others() -> Result<()> {
    for by in [By::APerson, By::TheNextRun] {
        let mut w = World::open(vec![Member::card(); 3]).await?;
        w.split(1, 0, PART).await?;
        two_pay_for_one(w, 0, false, by).await?;
    }
    Ok(())
}

#[tokio::test]
async fn another_member_gets_their_part_back_and_pays_it_again_once() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.split(1, 0, PART).await?;
    two_pay_for_one(w, 0, true, By::TheNextRun).await
}

/// 8.875 percent is added to each price. The list shows what the days cost without it.
async fn tax_is_added(whole: bool) -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let month = w.adds_a_tax(88_750).await?;
    w.leaves_out(&[1]).await?;
    if whole {
        let march = w.only_this_waits(1, MARCH, PRICE).await?;
        w.is_billed_and_paid(&march).await?;
        w.has_paid_exactly(1, month).await?;
        w.last_day(1, day("2031-03-10")?).await?;
        w.days(1).await?;
        w.bill().await?;
        let billed = w.billed_in_all(w.account(1)).await?;
        ensure!((billed - 4_530).abs() <= 1, "ten days come to 41.61 and 3.69 of tax, and {billed} is billed");
        w.last_day(1, None).await?;
    } else {
        w.last_day(1, day("2031-03-10")?).await?;
        let ten = w.only_this_waits(1, MARCH, TEN_DAYS).await?;
        w.is_billed_and_paid(&ten).await?;
        w.last_day(1, None).await?;
        let rest = w.only_this_waits(1, MARCH, THE_REST).await?;
        w.is_billed_and_paid(&rest).await?;
    }
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    // Tax is rounded on each bill, so two bills can come to a cent more or less than one.
    let billed = w.billed_in_all(w.account(1)).await?;
    ensure!((billed - 2 * month).abs() <= 1, "two months with tax come to {}, and {billed} is billed", 2 * month);
    w.owes_more(1, billed - 2 * month);
    w.has_paid_exactly(1, billed).await?;
    for n in [0, 2] {
        w.has_paid_exactly(n, 2 * month).await?;
    }
    w.proven().await
}

#[tokio::test]
async fn tax_is_added_to_the_days_a_person_billed_and_to_the_others() -> Result<()> {
    tax_is_added(false).await
}

#[tokio::test]
async fn tax_is_given_back_with_the_days_and_billed_again_once() -> Result<()> {
    tax_is_added(true).await
}

/// From the fifteenth on the member belongs to another club. Each club bills its own days once.
#[tokio::test]
async fn two_clubs_bill_one_month_and_each_of_them_its_own_days() -> Result<()> {
    let mut p = Places::open(3, &[Club::new("Tidewater South", "USD")], Vec::new()).await?;
    p.w.leaves_out(&[1]).await?;
    p.sells_the_plan(1, "USD").await?;
    let there = p.moves_to(1, 1, "2031-03-15").await?;
    let here = p.w.only_this_waits(1, MARCH, 5_825).await?;
    p.w.is_billed_and_paid(&here).await?;
    p.bills(1).await?;
    let (one, two) = (p.w.billed_in_all(p.w.account(1)).await?, p.w.billed_in_all(&there).await?);
    ensure!((one, two) == (5_825, PRICE - 5_825), "one month belongs to two clubs, and they billed {one} and {two}");
    until_month(&mut p.w, 4).await?;
    p.w.bill().await?;
    p.bills(1).await?;
    let (one, two) = (p.w.billed_in_all(p.w.account(1)).await?, p.w.billed_in_all(&there).await?);
    ensure!((one, two) == (5_825, 2 * PRICE - 5_825), "after two months the clubs billed {one} and {two}");
    ensure!(p.w.not_billed().await?.is_empty(), "every day is billed, and the list has {:?}", p.w.not_billed().await?);
    Ok(())
}

/// A price is seven times what it was. A person bills one month at it by hand, which is no yes to the months that follow.
#[tokio::test]
async fn a_raised_price_is_asked_about_again_after_a_bill_by_hand() -> Result<()> {
    const RAISED: i64 = 7 * PRICE;
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    w.costs_from(1, RAISED, "2031-04-01").await?;
    until_month(&mut w, 4).await?;
    w.bill().await?;
    ensure!(w.took(1).await? == PRICE, "nobody said yes to {RAISED}, and {} was taken", w.took(1).await?);
    let april = w.only_this_waits(1, APRIL, RAISED).await?;
    w.is_billed_and_paid(&april).await?;
    ensure!(w.took(1).await? == PRICE + RAISED, "one month was billed by hand and paid, and {} was taken", w.took(1).await?);

    until_month(&mut w, 5).await?;
    let run = w.bill().await?;
    w.days(1).await?;
    ensure!(
        w.took(1).await? == PRICE + RAISED,
        "CHARGED WITHOUT A YES: a bill by hand was taken for a yes to the next month, and {} was taken",
        w.took(1).await?
    );
    w.only_this_waits(1, "2031-05-01", RAISED).await?;
    w.owes_more(1, 2 * (RAISED - PRICE));
    w.holds().await?;

    w.says_the_amount_is_right(&run, 1, RAISED).await?;
    w.finished(&run).await?;
    w.rest().await?;
    ensure!(w.not_billed().await?.is_empty(), "a person said yes, and the list has {:?}", w.not_billed().await?);
    w.has_paid_exactly(1, PRICE + 2 * RAISED).await?;
    for n in [0, 2] {
        w.has_paid_exactly(n, 3 * PRICE).await?;
    }
    w.proven().await
}

/// `PROOF_SEED=<seed> PROOF_WORLDS=1` shows one again.
#[tokio::test]
async fn every_day_is_settled_once_whatever_happens_on_the_way() -> Result<()> {
    let number = |name: &str, usual: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(usual);
    let first = number("PROOF_SEED", 1_000);
    // Each of them is told to its end, so that every seed that shows something is named.
    let mut red = Vec::new();
    for seed in first..first + number("PROOF_WORLDS", 3) {
        if let Err(why) = lives(seed).await {
            eprintln!("PROOF_SEED={seed} is red: {why:#}");
            red.push(seed);
        }
    }
    ensure!(red.is_empty(), "days were lost or counted twice in the worlds of the seeds {red:?}");
    Ok(())
}
