//! Stories of the steps a club takes about a bill nobody paid, while somebody saves them in the settings.
//! What was done stays done: a card is not charged and a payer not told again because of it.

use anyhow::{Result, ensure};
use harbor_proof::bank::Next;
use harbor_proof::steps::try_again;
use harbor_proof::world::{Member, PRICE, World};
use serde_json::Value;

/// A new club tells the payer at once, tries again after 3 and 7 days, and tells them again after 8.
const AS_THEY_ARE: [i64; 3] = [0, 3, 7];
const TOLD: i64 = 2;
/// Long enough for every step of a new club.
const ALL_STEPS: u32 = 22;

/// A member whose card is refused for the month, and every time after that.
async fn never_works() -> Result<World> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into()); 20]).await?;
    w.bill().await?;
    Ok(w)
}

/// They pay at the desk in the end. From then on there is no step to take, whoever saves what.
async fn paid_in_the_end(mut w: World, asked: &[i64]) -> Result<()> {
    w.holds().await?;
    ensure!(w.cash(0, PRICE).await?, "the desk could not take what they owe");
    let steps = w.steps().await?;
    w.nights_while_steps_are_saved(2, &steps).await?;
    assert_eq!(w.days_asked(0).await?, asked, "the card was charged after they had paid");
    w.proven().await
}

#[tokio::test]
async fn steps_that_are_saved_again_every_day_are_taken_once() -> Result<()> {
    let mut w = never_works().await?;
    w.nobody_sends_word();
    let steps = w.steps().await?;
    w.save_steps(&steps).await?;
    w.nights_while_steps_are_saved(ALL_STEPS, &steps).await?;
    assert_eq!(w.days_asked(0).await?, AS_THEY_ARE, "the days on which the card was charged");
    assert_eq!(w.told_in_all("debt.message_due").await?, TOLD, "each message is due once");
    paid_in_the_end(w, &AS_THEY_ARE).await
}

/// Somebody takes out the steps that were done and puts them back the next day.
#[tokio::test]
async fn a_step_that_was_done_and_is_put_back_is_not_taken_again() -> Result<()> {
    let mut w = never_works().await?;
    w.days(4).await?;
    let steps = w.steps().await?;
    let still_to_come: Vec<_> = steps.iter().filter(|s| s["after_days"].as_i64() > Some(4)).cloned().collect();
    ensure!(still_to_come.len() < steps.len(), "none of these steps can be done by now: {steps:?}");
    w.save_steps(&still_to_come).await?;
    w.days(1).await?;
    w.save_steps(&steps).await?;
    w.days(ALL_STEPS - 5).await?;
    assert_eq!(w.days_asked(0).await?, AS_THEY_ARE, "the days on which the card was charged");
    assert_eq!(w.told_in_all("debt.message_due").await?, TOLD, "each message is due once");
    paid_in_the_end(w, &AS_THEY_ARE).await
}

/// A new step is taken when its day comes, and the ones that were done stay done.
#[tokio::test]
async fn a_step_that_is_added_is_taken_once_and_no_other_again() -> Result<()> {
    let mut w = never_works().await?;
    w.nobody_sends_word();
    w.days(4).await?;
    let mut steps = w.steps().await?;
    steps.push(try_again(10));
    w.nights_while_steps_are_saved(ALL_STEPS - 4, &steps).await?;
    let asked = [0, 3, 7, 10];
    assert_eq!(w.days_asked(0).await?, asked, "the days on which the card was charged");
    assert_eq!(w.told_in_all("debt.message_due").await?, TOLD, "each message is due once");
    paid_in_the_end(w, &asked).await
}

/// The same steps, with the one that tries again after `from` days on another day.
fn moved(steps: &[Value], from: i64, to: i64) -> Vec<Value> {
    steps.iter().map(|s| if *s == try_again(from) { try_again(to) } else { s.clone() }).collect()
}

/// The first try was made and is put on a day that is still to come. The second was not, and waits for its new day.
#[tokio::test]
async fn a_step_that_was_done_is_not_taken_again_on_another_day() -> Result<()> {
    let mut w = never_works().await?;
    w.nobody_sends_word();
    w.days(4).await?;
    let steps = w.steps().await?;
    let changed = moved(&moved(&steps, 3, 5), 7, 9);
    ensure!(changed.contains(&try_again(5)) && changed.contains(&try_again(9)), "these are not the steps of a new club: {steps:?}");
    w.nights_while_steps_are_saved(ALL_STEPS - 4, &changed).await?;
    let asked = [0, 3, 9];
    assert_eq!(w.days_asked(0).await?, asked, "the days on which the card was charged");
    assert_eq!(w.told_in_all("debt.message_due").await?, TOLD, "each message is due once");
    paid_in_the_end(w, &asked).await
}

/// New steps for days that this debt has behind it, and for the day it is at.
#[tokio::test]
async fn a_step_for_a_day_that_has_gone_by_is_never_taken_late() -> Result<()> {
    let mut w = never_works().await?;
    w.nobody_sends_word();
    w.days(5).await?;
    let mut steps = w.steps().await?;
    steps.extend([try_again(2), try_again(5)]);
    w.nights_while_steps_are_saved(ALL_STEPS - 5, &steps).await?;
    assert_eq!(w.days_asked(0).await?, AS_THEY_ARE, "the days on which the card was charged");
    assert_eq!(w.told_in_all("debt.message_due").await?, TOLD, "each message is due once");
    paid_in_the_end(w, &AS_THEY_ARE).await
}

#[tokio::test]
async fn a_debt_that_begins_later_goes_by_the_new_steps() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.nobody_sends_word();
    w.next(0, vec![Next::Refuse("12".into()); 20]).await?;
    let steps = moved(&moved(&w.steps().await?, 3, 2), 7, 5);
    w.save_steps(&steps).await?;
    w.bill().await?;
    w.nights_while_steps_are_saved(ALL_STEPS, &steps).await?;
    let asked = [0, 2, 5];
    assert_eq!(w.days_asked(0).await?, asked, "the days on which the card was charged");
    assert_eq!(w.told_in_all("debt.message_due").await?, TOLD, "each message is due once");
    paid_in_the_end(w, &asked).await
}
