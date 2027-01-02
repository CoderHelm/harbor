//! Stories of a membership that several pay for, in a month that comes in more than one bill. A fixed amount counts once for a
//! membership and month. Each later bill takes only what is left of it, and whoever pays the rest pays the others.

use anyhow::{Context, Result, ensure};
use chrono::Datelike;
use harbor_proof::bank::Next;
use harbor_proof::places::{Club, Places};
use harbor_proof::shared::There;
use harbor_proof::stopped::Saving;
use harbor_proof::unbilled::Decides;
use harbor_proof::world::{FINANCE, Member, PRICE, World, YEAR};

const MARCH: &str = "2031-03-01";
/// What the other payer has agreed to for each month.
const PART: i64 = 5_000;
/// The first ten of the 31 days of March, and the others.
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

/// Who sees to the days that are open.
#[derive(Clone, Copy, PartialEq)]
enum By {
    APerson,
    TheNextRun,
}

/// A person bills the one month on the list, and everybody who got a bill pays it.
async fn a_person_bills(w: &World, amount: i64, payers: &[usize]) -> Result<()> {
    let open = w.only_this_waits(1, MARCH, amount).await?;
    w.decides(FINANCE, Decides::ToBill, &open).await?.done()?;
    for n in payers {
        w.pays_what_is_open(*n).await?;
    }
    Ok(())
}

/// The run of April comes. Then each has paid exactly this much for both months, and everybody else their own.
async fn after_april(w: World, these: &[(usize, i64)]) -> Result<()> {
    after_april_but(w, these, None).await
}

/// The same when the club gave up on this much that one of them was billed.
async fn after_april_but(mut w: World, these: &[(usize, i64)], given_up: Option<(usize, i64)>) -> Result<()> {
    until_month(&mut w, 4).await?;
    w.bill().await?;
    w.rest().await?;
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the list has {:?}", w.not_billed().await?);
    w.are_billed("After March and April", these).await?;
    for (n, amount) in these {
        let off = given_up.filter(|(who, _)| who == n).map_or(0, |(_, off)| off);
        w.has_paid_all_but(*n, *amount, off).await?;
        w.owes_in_all(*n, *amount - off)?;
    }
    w.proven().await
}

/// A company has a part of the second member's bill, and the run of March left both out.
async fn a_company_has_a_part() -> Result<(World, usize)> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let company = w.company_pays(1, PART, "visa").await?;
    w.leaves_out(&[1, company]).await?;
    Ok((w, company))
}

/// The same after a person billed the first ten days, which all went to the company.
async fn ten_days_went_to_the_company() -> Result<(World, usize)> {
    let (w, company) = a_company_has_a_part().await?;
    last_day(&w, "2031-03-10").await?;
    a_person_bills(&w, TEN_DAYS, &[company]).await?;
    w.are_billed("After ten days", &[(1, 0), (company, TEN_DAYS)]).await?;
    Ok((w, company))
}

/// The run bills the days up to a last one, and then the member stays.
async fn the_run_comes_first(last: &str, by: By) -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let company = w.company_pays(1, PART, "visa").await?;
    last_day(&w, last).await?;
    w.bill().await?;
    let some = w.billed_in_all(w.account(1)).await? + w.billed_in_all(w.account(company)).await?;
    let theirs = PART.min(some);
    w.are_billed("After the run", &[(1, some - theirs), (company, theirs)]).await?;
    w.last_day(1, None).await?;
    if by == By::APerson {
        w.days(1).await?;
        a_person_bills(&w, PRICE - some, &[1, company]).await?;
        w.are_billed("After all of March", &[(1, PRICE - PART), (company, PART)]).await?;
    } else {
        w.only_this_waits(1, MARCH, PRICE - some).await?;
    }
    after_april(w, &[(1, 2 * (PRICE - PART)), (company, 2 * PART)]).await
}

#[tokio::test]
async fn a_later_bill_takes_only_what_a_run_left_of_the_amount() -> Result<()> {
    the_run_comes_first("2031-03-10", By::APerson).await
}

#[tokio::test]
async fn a_later_bill_takes_nothing_when_a_run_took_all_of_the_amount() -> Result<()> {
    the_run_comes_first("2031-03-20", By::APerson).await
}

#[tokio::test]
async fn the_next_run_takes_only_what_the_one_before_left_of_the_amount() -> Result<()> {
    the_run_comes_first("2031-03-10", By::TheNextRun).await
}

#[tokio::test]
async fn the_next_run_takes_nothing_when_the_one_before_took_all_of_the_amount() -> Result<()> {
    the_run_comes_first("2031-03-20", By::TheNextRun).await
}

#[tokio::test]
async fn three_bills_of_one_month_take_the_amount_once() -> Result<()> {
    let (mut w, company) = a_company_has_a_part().await?;
    let mut billed = 0;
    for last in [Some("2031-03-05"), Some("2031-03-10"), None] {
        w.last_day(1, last.map(str::parse).transpose()?).await?;
        let open = w.waits_in_all(1).await?;
        a_person_bills(&w, open, &[1, company]).await?;
        billed += open;
        let theirs = PART.min(billed);
        w.are_billed(&format!("With {last:?} as the last day"), &[(1, billed - theirs), (company, theirs)]).await?;
        w.days(1).await?;
    }
    ensure!(billed == PRICE, "three bills come to {billed}, and the month costs {PRICE}");
    after_april(w, &[(1, 2 * (PRICE - PART)), (company, 2 * PART)]).await
}

/// Staff take the first bill of the company off again, or this much of it. That is about this one bill, so what it took of the
/// amount stays taken, and the company is not asked for it again in the next bill of the month.
async fn the_first_bill_is_credited(amount: Option<i64>) -> Result<()> {
    let (mut w, company) = ten_days_went_to_the_company().await?;
    w.takes_off_the_newest_bill(company, amount).await?;
    let off = amount.unwrap_or(TEN_DAYS);
    w.are_billed("After the credit note", &[(1, 0), (company, TEN_DAYS - off)]).await?;
    the_others_take_what_is_left(&mut w, company, off).await?;
    after_april(w, &[(1, 2 * (PRICE - PART)), (company, 2 * PART - off)]).await
}

/// The others of March come in two bills. This much was taken off the first one.
async fn the_others_take_what_is_left(w: &mut World, company: usize, off: i64) -> Result<()> {
    let mut march = TEN_DAYS;
    for last in [Some("2031-03-20"), None] {
        w.days(1).await?;
        w.last_day(1, last.map(str::parse).transpose()?).await?;
        let open = w.waits_in_all(1).await?;
        a_person_bills(w, open, &[1, company]).await?;
        march += open;
        let theirs = PART.min(march);
        w.are_billed(&format!("With {last:?} as the last day"), &[(1, march - theirs), (company, theirs - off)]).await?;
    }
    ensure!(march == PRICE, "March costs {PRICE}, and its bills came to {march}");
    Ok(())
}

#[tokio::test]
async fn a_credit_note_in_full_leaves_the_amount_taken() -> Result<()> {
    the_first_bill_is_credited(None).await
}

#[tokio::test]
async fn a_credit_note_in_part_leaves_the_amount_taken() -> Result<()> {
    the_first_bill_is_credited(Some(2_000)).await
}

/// The company's card is refused for the first bill, and the club gives up on it.
#[tokio::test]
async fn a_debt_written_off_leaves_the_amount_taken() -> Result<()> {
    let (mut w, company) = a_company_has_a_part().await?;
    last_day(&w, "2031-03-10").await?;
    a_person_bills(&w, TEN_DAYS, &[]).await?;
    w.next(company, vec![Next::Refuse("12".into())]).await?;
    w.charge(company, TEN_DAYS, None).await?.went()?;
    ensure!(w.took(company).await? == 0, "the card was refused, and money was taken");
    w.writes_off(company).await?;
    w.are_billed("After the debt was written off", &[(1, 0), (company, TEN_DAYS)]).await?;
    the_others_take_what_is_left(&mut w, company, 0).await?;
    after_april_but(w, &[(1, 2 * (PRICE - PART)), (company, 2 * PART)], Some((company, TEN_DAYS))).await
}

/// A company has a part of what the second member pays for a year, and the run of March left both out.
async fn a_company_has_a_part_of_a_year() -> Result<(World, usize)> {
    let mut w = World::open(vec![Member::card(), Member::by_the_year(), Member::card()]).await?;
    let company = w.company_pays(1, PART, "visa").await?;
    w.leaves_out(&[1, company]).await?;
    Ok((w, company))
}

/// The member pays by the month from the twentieth on. The run of April leaves both out as well, and the one of May does not look at
/// March. So April and May are billed before a person bills March, and they take nothing of the amount for the days before.
#[tokio::test]
async fn a_year_that_ends_at_a_monthly_plan_has_an_amount_of_its_own() -> Result<()> {
    let (mut w, company) = a_company_has_a_part_of_a_year().await?;
    w.pays_by_the_month_from(1, "2031-03-20").await?;
    until_month(&mut w, 4).await?;
    w.leaves_out(&[1, company]).await?;
    until_month(&mut w, 5).await?;
    w.bill().await?;
    w.are_billed("After April and May", &[(1, 2 * (PRICE - PART)), (company, 2 * PART)]).await?;

    // Until the nineteenth it is a part of the year, and after that what the month costs less its first 19 days.
    let march = YEAR * 19 / 366 + PRICE - PRICE * 19 / 31;
    w.days(1).await?;
    a_person_bills(&w, march, &[1, company]).await?;
    w.are_billed("After March as well", &[(1, march + 2 * PRICE - 3 * PART), (company, 3 * PART)]).await?;

    until_month(&mut w, 6).await?;
    w.bill().await?;
    w.rest().await?;
    ensure!(w.not_billed().await?.is_empty(), "everybody is billed, and the list has {:?}", w.not_billed().await?);
    for (n, amount) in [(1, march + 3 * PRICE - 4 * PART), (company, 4 * PART)] {
        w.are_billed("After June", &[(n, amount)]).await?;
        w.has_paid_exactly(n, amount).await?;
        w.owes_in_all(n, amount)?;
    }
    w.proven().await
}

/// The member goes over to paying by the month on the first of April, and takes it back the same day. The run of April had billed
/// March and April by then, and both took the amount that the company pays once a year. No run moves that money. A person is told of it, once,
/// until they give it back.
#[tokio::test]
async fn a_fixed_amount_billed_twice_in_a_year_is_named_until_it_is_given_back() -> Result<()> {
    let (mut w, company) = a_company_has_a_part_of_a_year().await?;
    until_month(&mut w, 4).await?;
    w.pays_by_the_month_from(1, "2031-04-01").await?;
    w.bill().await?;
    let march = YEAR * 31 / 366;
    w.are_billed("After March and April", &[(1, march + PRICE - 2 * PART), (company, 2 * PART)]).await?;
    w.takes_the_last_change_back(1).await?;

    let mut runs = Vec::new();
    for month in [5, 6] {
        until_month(&mut w, month).await?;
        runs.push(w.bill().await?);
        w.are_billed("After the rest of the year", &[(1, YEAR - 2 * PART), (company, 2 * PART)]).await?;
        for run in &runs {
            let named = w.is_above_a_fixed_amount(run).await?;
            ensure!(named == [(company, PART)], "NOBODY IS TOLD, or not once: {company} was billed {PART} above the amount, and the check names {named:?}");
        }
    }
    w.rest().await?;
    w.has_paid_exactly(1, YEAR - 2 * PART).await?;
    w.has_paid_exactly(company, 2 * PART).await?;

    w.gives_credit_for(company, 1, PART).await?;
    for run in &runs {
        let named = w.is_above_a_fixed_amount(run).await?;
        ensure!(named.is_empty(), "it was given back, and the check still names {named:?}");
    }
    ensure!(w.credit_of(company).await? == PART, "the company has {} of credit, and was given {PART}", w.credit_of(company).await?);
    ensure!(w.took(company).await? == 2 * PART, "money moved: {} was taken from the company", w.took(company).await?);
    w.owes_in_all(1, YEAR - 2 * PART)?;
    w.owes_in_all(company, 2 * PART)?;
    w.proven().await
}

/// All of March is billed in two bills. The last day moves before the end of the first one, and a run gives the others back. Then
/// the member stays after all.
#[tokio::test]
async fn what_a_run_gave_back_of_two_bills_is_free_again_once() -> Result<()> {
    let (mut w, company) = a_company_has_a_part().await?;
    last_day(&w, "2031-03-05").await?;
    let five = w.waits_in_all(1).await?;
    last_day(&w, "2031-03-10").await?;
    a_person_bills(&w, TEN_DAYS, &[company]).await?;
    w.last_day(1, None).await?;
    a_person_bills(&w, THE_REST, &[1, company]).await?;
    w.are_billed("After two bills", &[(1, PRICE - PART), (company, PART)]).await?;

    last_day(&w, "2031-03-05").await?;
    w.days(1).await?;
    w.bill().await?;
    w.are_billed("After a run gave the others back", &[(1, 0), (company, five)]).await?;
    w.last_day(1, None).await?;
    w.days(1).await?;
    w.bill().await?;
    w.are_billed("After the member stayed", &[(1, PRICE - PART), (company, PART)]).await?;
    after_april(w, &[(1, 2 * (PRICE - PART)), (company, 2 * PART)]).await
}

/// From the eleventh on the company pays another amount. The month takes no more than the higher of the two.
async fn the_amount_changes(to: i64) -> Result<()> {
    let (w, company) = ten_days_went_to_the_company().await?;
    w.last_day(1, None).await?;
    w.pays_another_amount(1, company, to, "2031-03-11").await?;
    a_person_bills(&w, THE_REST, &[1, company]).await?;
    let march = to.max(TEN_DAYS);
    w.are_billed("After all of March", &[(1, PRICE - march), (company, march)]).await?;
    after_april(w, &[(1, 2 * PRICE - march - to), (company, march + to)]).await
}

#[tokio::test]
async fn a_higher_amount_within_a_month_takes_only_what_is_left_of_it() -> Result<()> {
    the_amount_changes(6_000).await
}

#[tokio::test]
async fn a_lower_amount_within_a_month_takes_nothing_when_more_was_billed() -> Result<()> {
    the_amount_changes(3_000).await
}

#[tokio::test]
async fn an_amount_that_begins_within_a_month_counts_from_its_first_day() -> Result<()> {
    let mut w = World::with_one_left_out().await?;
    last_day(&w, "2031-03-10").await?;
    a_person_bills(&w, TEN_DAYS, &[1]).await?;
    w.last_day(1, None).await?;
    let company = w.company_pays_from(Some("2031-03-11".parse()?), 1, PART, "visa").await?;
    w.days(1).await?;
    a_person_bills(&w, THE_REST, &[1, company]).await?;
    w.are_billed("After all of March", &[(1, PRICE - PART), (company, PART)]).await?;
    after_april(w, &[(1, 2 * (PRICE - PART)), (company, 2 * PART)]).await
}

/// Two companies have a fixed amount each. The first ten days are less than the first of them, and the first twenty are more than both.
async fn two_companies_have_a_part(last: &str) -> Result<()> {
    const SECOND: i64 = 3_000;
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let one = w.company_pays(1, PART, "visa").await?;
    let two = w.company_pays(1, SECOND, "visa").await?;
    w.leaves_out(&[1, one, two]).await?;
    let mut billed = 0;
    for last in [Some(last), None] {
        w.last_day(1, last.map(str::parse).transpose()?).await?;
        let open = w.waits_in_all(1).await?;
        a_person_bills(&w, open, &[1, one, two]).await?;
        billed += open;
        let first = PART.min(billed);
        let second = SECOND.min(billed - first);
        w.are_billed(&format!("With {last:?} as the last day"), &[(1, billed - first - second), (one, first), (two, second)]).await?;
        w.days(1).await?;
    }
    after_april(w, &[(1, 2 * (PRICE - PART - SECOND)), (one, 2 * PART), (two, 2 * SECOND)]).await
}

#[tokio::test]
async fn two_amounts_are_each_taken_once_when_the_first_bill_is_small() -> Result<()> {
    two_companies_have_a_part("2031-03-10").await
}

#[tokio::test]
async fn two_amounts_are_each_taken_once_when_the_first_bill_is_large() -> Result<()> {
    two_companies_have_a_part("2031-03-20").await
}

/// Forty percent is forty percent of each bill, however many there are.
#[tokio::test]
async fn a_share_in_percent_is_taken_of_every_bill() -> Result<()> {
    let of = |amount: i64| (amount * 40 + 50) / 100;
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.split_percent(1, 0, 40, MARCH).await?;
    w.leaves_out(&[1, 0]).await?;
    for own in w.waits_for(0).await? {
        w.is_billed_and_paid(&own).await?;
    }
    last_day(&w, "2031-03-10").await?;
    w.days(1).await?;
    a_person_bills(&w, TEN_DAYS, &[0, 1]).await?;
    w.are_billed("After ten days", &[(1, TEN_DAYS - of(TEN_DAYS)), (0, PRICE + of(TEN_DAYS))]).await?;
    w.last_day(1, None).await?;
    w.days(1).await?;
    a_person_bills(&w, THE_REST, &[0, 1]).await?;
    let march = of(TEN_DAYS) + of(THE_REST);
    w.are_billed("After all of March", &[(1, PRICE - march), (0, PRICE + march)]).await?;
    after_april(w, &[(1, 2 * PRICE - march - of(PRICE)), (0, 2 * PRICE + march + of(PRICE))]).await
}

/// The run of April takes the other days of March, and a person bills them at that very moment.
async fn at_the_same_moment(the_run_first: bool) -> Result<()> {
    let (mut w, company) = ten_days_went_to_the_company().await?;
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
        tokio::try_join!(w.decides(FINANCE, Decides::ToBill, &rest), let_go)?.0
    } else {
        w.decides_while(Saving::Decision, Decides::ToBill, &rest, start()).await?
    };
    let went = said.went()?;
    eprintln!("the run came first: {the_run_first}, and the person was answered {}: {}", said.status, said.body);
    w.is_taken_up_again(&run).await?;
    w.finished(&run).await?;
    let theirs = w.billed_in_all(w.account(company)).await?;
    ensure!(theirs <= 2 * PART, "MORE THAN THEY AGREED TO: {PART} of each month is theirs, and {theirs} is billed for two");
    if went {
        w.pays_what_is_open(1).await?;
        w.pays_what_is_open(company).await?;
    }
    // Whoever the run passed over because a person came first is billed for April by another one.
    w.days(1).await?;
    after_april(w, &[(1, 2 * (PRICE - PART)), (company, 2 * PART)]).await
}

#[tokio::test]
async fn a_person_and_then_a_run_take_the_amount_once_between_them() -> Result<()> {
    at_the_same_moment(false).await
}

#[tokio::test]
async fn a_run_and_then_a_person_take_the_amount_once_between_them() -> Result<()> {
    at_the_same_moment(true).await
}

/// One run bills March and April together, or what is left of March together with April. Each month has an amount of its own.
async fn two_months_come_together(ten_days_were_billed: bool) -> Result<()> {
    let (mut w, company) = if ten_days_were_billed { ten_days_went_to_the_company().await? } else { a_company_has_a_part().await? };
    w.last_day(1, None).await?;
    until_month(&mut w, 4).await?;
    w.only_this_waits(1, MARCH, if ten_days_were_billed { THE_REST } else { PRICE }).await?;
    w.bill().await?;
    w.are_billed("After one run for both months", &[(1, 2 * (PRICE - PART)), (company, 2 * PART)]).await?;
    after_april(w, &[(1, 2 * (PRICE - PART)), (company, 2 * PART)]).await
}

#[tokio::test]
async fn two_months_on_one_bill_have_an_amount_each() -> Result<()> {
    two_months_come_together(false).await
}

#[tokio::test]
async fn the_rest_of_a_month_and_the_next_one_on_one_bill_have_an_amount_each() -> Result<()> {
    two_months_come_together(true).await
}

/// What the plan asks for once, on joining.
const FEE: i64 = 3_500;

/// The second member buys the plan once more on the third of March, with a fee on joining. A company has a part of that one.
async fn joins_with_a_fee() -> Result<(World, String, usize)> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let new = w.buys_one_more(1, Some(FEE)).await?;
    let today = w.today()?;
    let company = w.company_pays_for(&new, Some(today), 1, PART, "visa").await?;
    Ok((w, new, company))
}

/// What the 29 days of March from the third on cost, to the nearest cent.
const FROM_THE_THIRD: i64 = (PRICE * 29 + 15) / 31;

/// Whoever the membership is billed to pays the whole fee, and the company pays its amount of the plan.
#[tokio::test]
async fn a_joining_fee_is_no_part_of_the_amount() -> Result<()> {
    let (mut w, _, company) = joins_with_a_fee().await?;
    w.bill().await?;
    let march = PRICE + FROM_THE_THIRD - PART + FEE;
    w.are_billed("After March", &[(1, march), (company, PART)]).await?;
    after_april(w, &[(1, march + 2 * PRICE - PART), (company, 2 * PART)]).await
}

/// The first bill has ten days, which cost less than the amount, and the fee. The fee takes nothing of what is left for the others.
#[tokio::test]
async fn a_joining_fee_takes_nothing_of_the_amount_that_is_left() -> Result<()> {
    let (mut w, new, company) = joins_with_a_fee().await?;
    w.ends_the_one(&new, Some("2031-03-12")).await?;
    w.bill().await?;
    w.are_billed("After ten days", &[(1, PRICE + FEE), (company, TEN_DAYS)]).await?;
    w.ends_the_one(&new, None).await?;
    // Two parts of a month can come to a cent less or more than one.
    let rest = w.waits_in_all(1).await?;
    ensure!((TEN_DAYS + rest - FROM_THE_THIRD).abs() <= 1, "ten of the 29 days are billed, and the list has {rest}");
    let march = PRICE + TEN_DAYS + rest - PART + FEE;
    after_april(w, &[(1, march + 2 * PRICE - PART), (company, 2 * PART)]).await
}

/// The run left them out, and a person bills the fee first and then the days. The company has no part of the fee.
#[tokio::test]
async fn a_joining_fee_that_a_person_bills_is_no_part_of_the_amount() -> Result<()> {
    let (mut w, _, company) = joins_with_a_fee().await?;
    w.leaves_out(&[1, company]).await?;
    let (fees, days): (Vec<_>, Vec<_>) = w.waits_for(1).await?.into_iter().partition(|u| u.fee);
    let [fee] = fees.as_slice() else { anyhow::bail!("one fee is open, and the list has {fees:?}") };
    ensure!(fee.amount == FEE, "joining costs {FEE}, and the list says {fee:?}");
    w.decides(FINANCE, Decides::ToBill, fee).await?.done()?;
    w.are_billed("After the fee", &[(1, FEE), (company, 0)]).await?;
    w.pays_what_is_open(1).await?;
    ensure!(days.len() == 2, "March of two memberships is open, and the list has {days:?}");
    for month in &days {
        w.days(1).await?;
        w.decides(FINANCE, Decides::ToBill, month).await?.done().context("the days of March")?;
        w.pays_what_is_open(1).await?;
        w.pays_what_is_open(company).await?;
    }
    let march = PRICE + FROM_THE_THIRD - PART + FEE;
    w.are_billed("After March", &[(1, march), (company, PART)]).await?;
    after_april(w, &[(1, march + 2 * PRICE - PART), (company, 2 * PART)]).await
}

/// The other system billed the first ten days. Harbor bills nothing more of that month for this membership until a person has said
/// how much of the amount was billed there, and shows it on the list meanwhile. The rest of the club is billed. After the answer
/// each pays what is left for them, once, and April costs what it always does.
async fn a_person_has_to_say_what_was_billed_there(the_files: There, the_answer: i64) -> Result<()> {
    let in_files = match the_files {
        There::Paid(minor) | There::Open(minor) => Some(minor),
        There::Unsaid => None,
    };
    let mut members = vec![Member::card(); 3];
    members[1].half_there = Some((0, the_files));
    let mut w = World::open(members).await?;
    w.bill().await?;
    ensure!(w.billed_in_all(w.account(1)).await? == 0, "nobody has said what was billed there, and the member was billed");
    ensure!(w.billed_in_all(w.account(0)).await? == PRICE, "one membership waits, and its other payer was not billed for their own");
    ensure!(w.billed_in_all(w.account(2)).await? == PRICE, "one membership waits, and somebody else was not billed");
    let march = w.only_this_waits(1, MARCH, THE_REST).await?;
    w.asks_what_was_billed(&march, 0, PART, in_files).await?;

    let said = w.decides(FINANCE, Decides::ToBill, &march).await?;
    ensure!(said.status == 409, "nobody has answered, and the month could be billed: {} {}", said.status, said.body);
    for (there, why) in [(None, "an empty field"), (Some(PART + 1), "more than the whole amount"), (Some(-1), "less than nothing")] {
        let said = w.says_what_was_billed(&march, 0, PART, there).await?;
        ensure!(said.status == 422, "{why} was taken for an answer: {} {}", said.status, said.body);
    }
    w.a_key_may_not_say_what_was_billed(&march, 0, PART).await?;
    let left = PART - the_answer;
    let shown = w.would_be_billed(&march, (1, 0), PART, the_answer).await?;
    ensure!(shown == [THE_REST - left, left], "{the_answer} was billed there, so {left} is left of the amount, and Harbor shows {shown:?}");
    w.are_billed("Before the answer", &[(1, 0), (0, PRICE)]).await?;

    w.says_what_was_billed(&march, 0, PART, Some(the_answer)).await?.done()?;
    w.are_billed("After the answer", &[(1, THE_REST - left), (0, PRICE + left)]).await?;
    let said = w.says_what_was_billed(&march, 0, PART, Some(the_answer)).await?;
    ensure!(said.status == 409, "somebody has answered, and a second answer was taken: {} {}", said.status, said.body);
    for n in [0, 1] {
        w.pays_what_is_open(n).await?;
    }
    after_april(w, &[(1, THE_REST - left + PRICE - PART), (0, 2 * PRICE + left + PART)]).await
}

#[tokio::test]
async fn a_month_half_billed_there_waits_until_a_person_confirms_what_the_files_say() -> Result<()> {
    a_person_has_to_say_what_was_billed_there(There::Paid(TEN_DAYS), TEN_DAYS).await
}

/// Whoever is asked for a bill there and did not pay it yet is not asked for the same part here.
#[tokio::test]
async fn a_month_half_billed_there_waits_also_when_that_bill_is_still_open() -> Result<()> {
    a_person_has_to_say_what_was_billed_there(There::Open(TEN_DAYS), TEN_DAYS).await
}

/// The old system billed the other payer nothing of the ten days, so the whole amount is left.
#[tokio::test]
async fn a_month_half_billed_there_waits_until_a_person_says_what_was_billed() -> Result<()> {
    a_person_has_to_say_what_was_billed_there(There::Unsaid, 0).await
}

/// The old system billed the whole amount with the ten days, so the member pays all that is left.
#[tokio::test]
async fn nothing_is_left_when_the_old_system_billed_the_whole_amount() -> Result<()> {
    a_person_has_to_say_what_was_billed_there(There::Unsaid, PART).await
}

/// From the fifteenth on the member belongs to another club. Each club bills its own days, and the amount counts once for both.
#[tokio::test]
async fn two_clubs_that_bill_one_month_take_the_amount_once() -> Result<()> {
    const HERE: i64 = 5_825;
    let mut p = Places::open(3, &[Club::new("Tidewater South", "USD")], Vec::new()).await?;
    p.w.split(1, 0, PART).await?;
    p.w.leaves_out(&[1, 0]).await?;
    for own in p.w.waits_for(0).await? {
        p.w.is_billed_and_paid(&own).await?;
    }
    p.sells_the_plan(1, "USD").await?;
    p.moves_to(1, 1, "2031-03-15").await?;
    a_person_bills(&p.w, HERE, &[]).await?;
    let mut owed = [(HERE - PART, PRICE + PART), (PRICE - HERE, 0)];
    p.bills(1).await?;
    are_billed_at_each(&p, "After March", owed).await?;
    until_month(&mut p.w, 4).await?;
    p.w.bill().await?;
    p.bills(1).await?;
    owed[0].1 += PRICE;
    owed[1].0 += PRICE - PART;
    owed[1].1 += PART;
    are_billed_at_each(&p, "After March and April", owed).await?;
    ensure!(p.w.not_billed().await?.is_empty(), "every day is billed, and the list has {:?}", p.w.not_billed().await?);
    Ok(())
}

/// What each club has billed the member and the other payer so far.
async fn are_billed_at_each(p: &Places, when: &str, owed: [(i64, i64); 2]) -> Result<()> {
    let mut billed = [(0, 0); 2];
    for (club, both) in billed.iter_mut().enumerate() {
        *both = (p.w.is_billed_at(p.number_of(club), 1).await?, p.w.is_billed_at(p.number_of(club), 0).await?);
    }
    ensure!(billed == owed, "{when} the member and the other payer owe {owed:?} at the two clubs, and they were billed {billed:?}");
    Ok(())
}
