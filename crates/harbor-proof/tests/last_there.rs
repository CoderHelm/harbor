//! Stories of payers whose last bank debit in the other system may still come back when they change hands. Harbor bills
//! them nothing until somebody knows how it ended, and loses none of their days over it.

use anyhow::{Result, ensure};
use harbor_proof::beside::Stop;
use harbor_proof::world::{Member, PRICE, World};

/// The first pays by card and the second by bank debit. Harbor charges both from now on, and nobody knows whether the
/// last debit arrived.
async fn a_debit_is_open_there() -> Result<World> {
    let mut w = World::open_beside(vec![Member::card(), Member::debit()]).await?;
    w.nobody_knows_the_last_debits()?;
    w.hand_over(None, Stop::Really).await?;
    Ok(w)
}

/// Harbor bills this month, and asks the bank of the second one for nothing.
async fn only_the_card_is_billed(w: &mut World, day: &str) -> Result<()> {
    w.until(day, true).await?;
    let from = w.now()?;
    w.harbor_run().await?;
    w.days(3).await?;
    let (card, debit) = (w.ended_since(0, from).await?, w.ended_since(1, from).await?);
    ensure!(card.len() == 1, "the one who pays by card was to be charged once: {card:?}");
    ensure!(debit.is_empty(), "CHARGED by Harbor while their last debit there may still be taken: {debit:?}");
    Ok(())
}

/// Harbor bills this month, and the second one pays this much in all.
async fn now_the_debit_as_well(mut w: World, day: &str, amount: i64) -> Result<World> {
    w.until(day, true).await?;
    let from = w.now()?;
    w.harbor_run().await?;
    w.debits_arrive().await?;
    w.days(3).await?;
    let taken: i64 = w.ended_since(1, from).await?.iter().map(|(_, amount)| amount).sum();
    ensure!(taken == amount, "{amount} was due from them, and {taken} was taken");
    w.waits_for_nothing(1).await?;
    Ok(w)
}

#[tokio::test]
async fn whoever_has_an_open_debit_there_is_billed_once_somebody_knows_how_it_ended() -> Result<()> {
    let mut w = a_debit_is_open_there().await?;
    only_the_card_is_billed(&mut w, "2031-04-02").await?;
    w.waits_for_the_last_debit(1, PRICE).await?;
    w.the_last_debit_ended(1, None).await?;
    now_the_debit_as_well(w, "2031-05-02", 2 * PRICE).await?.proven().await
}

/// Somebody knows the day on which the bank cannot take it back any more. Nobody has to come back for that.
#[tokio::test]
async fn whoever_has_an_open_debit_there_until_a_day_is_billed_after_it() -> Result<()> {
    let mut w = a_debit_is_open_there().await?;
    w.the_last_debit_ended(1, Some("2031-04-20")).await?;
    only_the_card_is_billed(&mut w, "2031-04-02").await?;
    w.waits_for_the_last_debit(1, PRICE).await?;
    now_the_debit_as_well(w, "2031-05-02", 2 * PRICE).await?.proven().await
}

/// Nobody says anything for so long that no run reaches their first month any more. It waits for a person, and is not lost.
#[tokio::test]
async fn a_month_that_fell_due_while_the_debit_was_open_is_not_lost() -> Result<()> {
    let mut w = a_debit_is_open_there().await?;
    only_the_card_is_billed(&mut w, "2031-04-02").await?;
    only_the_card_is_billed(&mut w, "2031-05-02").await?;
    w.waits_for_the_last_debit(1, 2 * PRICE).await?;
    w.the_last_debit_ended(1, None).await?;
    let w = now_the_debit_as_well(w, "2031-06-02", 2 * PRICE).await?;
    let open = w.not_billed().await?;
    ensure!(
        open.len() == 1 && open[0].whose == 1 && open[0].month.starts_with("2031-04") && open[0].amount == PRICE,
        "April was billed nowhere, and the list says {open:?}"
    );
    w.proven().await
}
