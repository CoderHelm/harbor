//! Stories of an update on AWS, where the database user that runs Harbor is not the one that changes the tables. Between a
//! step and the end of the update the release from before goes on taking money, and has to be able to save that it did.

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use harbor_proof::bank::{Event, State};
use harbor_proof::rights::{FAILS, NO_CLOCKS, Pressed};
use harbor_proof::world::{Member, World, causes};

const LOCKER: i64 = 5_000;

/// Three members have paid the month under the release from before, and two of them rent a locker.
async fn a_month_is_paid() -> Result<World> {
    let mut w = World::open_under_the_older_functions(vec![Member::card(), Member::card(), Member::card()]).await?;
    w.bill().await?;
    w.until("2031-03-20", true).await?;
    for n in 1..3 {
        w.rents_a_locker(n, LOCKER).await?;
    }
    Ok(w)
}

/// What is wrong with a charge the provider was asked for while the update had not ended.
async fn wrong_with(w: &World, n: usize, from: DateTime<Utc>, answer: &str) -> Result<Option<String>> {
    let (there, here) = (w.ended_since(n, from).await?, w.newest_payment_is(n, from).await?);
    let right = there == [(State::Taken, LOCKER)] && here.as_deref() == Some("paid");
    Ok((!right).then(|| format!("member {n}: the provider has {there:?}, Harbor has {here:?}, and staff were answered {answer}")))
}

/// Whatever went wrong before, the money is taken once and everybody has paid what they owe.
async fn it_ends_well(mut w: World, from: DateTime<Utc>) -> Result<()> {
    w.days(1).await?;
    // Harbor said that nothing was changed. So staff press again, and only then.
    if w.ended_since(2, from).await?.is_empty() {
        w.charge(2, LOCKER, None).await?.done()?;
    }
    w.days(2).await?;
    for n in 1..3 {
        let there = w.ended_since(n, from).await?;
        ensure!(there == [(State::Taken, LOCKER)], "the locker of member {n} was not taken once: {there:?}");
    }
    w.rest().await?;
    for n in 0..3 {
        ensure!(w.owes(n).await? == 0, "member {n} still owes {}", w.owes(n).await?);
    }
    w.holds().await?;
    w.proven().await
}

/// Both are shown: what was wrong while the update had not ended, and whether it mended itself later.
fn both(wrong: &[String], end: Result<()>) -> Result<()> {
    let end = end.context("and it did not end well after the update either");
    if wrong.is_empty() {
        return end;
    }
    let later = end.map_or_else(|e| format!("{e:#}"), |()| "after the update everything was taken once and is paid".into());
    anyhow::bail!("money was not saved while the update had not ended. {}. Later: {later}", wrong.join("; "))
}

/// The provider answers for the first locker now, and the second is charged from its beginning. Gives what went wrong.
async fn money_meanwhile(w: &World, from: DateTime<Utc>, press: Pressed) -> Result<Vec<String>> {
    w.bank(Event::AnswersWait { on: false }).await?;
    let first = press.answer().await?;
    let second = w.charge(2, LOCKER, None).await?;
    // Whatever nobody waited for is read by the work of the night.
    w.nightly().await?;
    let mut wrong = Vec::new();
    for (n, said) in [(1, first), (2, second)] {
        wrong.extend(wrong_with(w, n, from, &format!("{}: {}", said.status, said.body)).await?);
    }
    Ok(wrong)
}

#[tokio::test]
async fn what_is_paid_while_an_update_has_not_ended_is_saved() -> Result<()> {
    let mut w = a_month_is_paid().await?;
    let from = w.now()?;
    let press = w.charge_without_an_answer(1, LOCKER).await?;
    let update = w.an_update_stands_at_its_end().await?;
    let wrong = money_meanwhile(&w, from, press).await?;
    w.the_update_ends(update).await?;
    both(&wrong, it_ends_well(w, from).await)
}

#[tokio::test]
async fn what_is_paid_after_an_update_has_failed_is_saved() -> Result<()> {
    let mut w = a_month_is_paid().await?;
    let from = w.now()?;
    let press = w.charge_without_an_answer(1, LOCKER).await?;
    causes(FAILS, 1)?;
    w.an_update_fails_at_its_last_step().await?;
    let wrong = money_meanwhile(&w, from, press).await?;
    w.the_update_is_repeated().await?;
    both(&wrong, it_ends_well(w, from).await)
}

/// After its last step an update brings the rules of the clocks, and holds the club while it writes them.
#[tokio::test]
async fn what_is_paid_while_an_update_brings_the_clocks_is_saved() -> Result<()> {
    let mut w = a_month_is_paid().await?;
    let from = w.now()?;
    let press = w.charge_without_an_answer(1, LOCKER).await?;
    let update = w.an_update_stands_at_the_clocks().await?;
    let wrong = money_meanwhile(&w, from, press).await?;
    w.the_clocks_are_saved(update).await?;
    both(&wrong, it_ends_well(w, from).await)
}

#[tokio::test]
async fn what_is_paid_after_an_update_could_not_bring_the_clocks_is_saved() -> Result<()> {
    let mut w = a_month_is_paid().await?;
    let from = w.now()?;
    let press = w.charge_without_an_answer(1, LOCKER).await?;
    causes(NO_CLOCKS, 1)?;
    w.an_update_fails_at_the_clocks().await?;
    let wrong = money_meanwhile(&w, from, press).await?;
    w.the_clocks_are_saved_after_all().await?;
    both(&wrong, it_ends_well(w, from).await)
}
