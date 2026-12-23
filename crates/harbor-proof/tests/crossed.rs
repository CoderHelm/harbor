//! Something else happens while Harbor does not know what became of its question.

use anyhow::{Result, ensure};
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::world::{Member, PRICE, World};

/// The regular work, twice, before anybody hears from the provider.
async fn regular_work_twice(w: &mut World) -> Result<()> {
    for _ in 0..2 {
        w.minutes(11)?;
        w.nightly().await?;
    }
    Ok(())
}

async fn refunds(w: &World) -> Result<usize> {
    Ok(w.book().await?.refunds.len())
}

/// Staff give a bank debit back and nobody hears whether that was done, and the bank takes the same debit back.
async fn a_debit_goes_back_twice(refund_first: bool, done: bool) -> Result<()> {
    let mut w = World::open(vec![Member::debit()]).await?;
    w.bill().await?;
    let debit = w.last_taken(0).await?;
    w.bank(Event::Settle { payment: debit.clone() }).await?;
    w.days(2).await?;
    let payment = w.payment(0).await?["id"].as_str().unwrap_or_default().to_string();
    let returned = Event::Chargeback { payment: debit, reason: "R10 Customer advises not authorized".into() };
    w.bank(Event::RefundsUnchecked).await?;
    w.bank(Event::RefundsLost { many: 3, done }).await?;
    if refund_first {
        ensure!(w.refund(0, &payment, false).await?, "the refund was not asked for, so this story shows nothing");
        w.bank(returned).await?;
    } else {
        // Harbor has not heard of it when staff press.
        w.bank(returned).await?;
        ensure!(w.refund(0, &payment, false).await?, "the refund was not asked for, so this story shows nothing");
    }
    w.bar(0, "the bank returned a debit as unauthorized")?;
    ensure!(refunds(&w).await? == usize::from(done), "the first request did not end as this story wants it");
    w.deliver().await?;
    regular_work_twice(&mut w).await?;
    w.refund(0, &payment, false).await?;
    w.days(4).await?;
    let given = refunds(&w).await?;
    ensure!(given == usize::from(done), "the bank had taken the debit back, and it was refunded {given} times as well");
    if !done {
        return w.proven().await;
    }
    // Both had left before anybody could know, so the payer has it twice and somebody has to be told.
    let page = w.get("/v1/payments?state=look&limit=200").await?;
    let listed = page["payments"].as_array().is_some_and(|all| all.iter().any(|p| p["id"] == payment.as_str()));
    ensure!(listed, "the payer has the money twice, and no list says so");
    Ok(())
}

#[tokio::test]
async fn a_refund_that_never_arrived_is_not_sent_after_the_bank_took_the_debit_back() -> Result<()> {
    a_debit_goes_back_twice(true, false).await
}

#[tokio::test]
async fn a_refund_nobody_heard_of_is_not_sent_again_after_the_bank_took_the_debit_back() -> Result<()> {
    a_debit_goes_back_twice(true, true).await
}

#[tokio::test]
async fn a_refund_that_never_arrived_is_not_sent_when_the_bank_was_first() -> Result<()> {
    a_debit_goes_back_twice(false, false).await
}

#[tokio::test]
async fn a_refund_nobody_heard_of_is_not_sent_again_when_the_bank_was_first() -> Result<()> {
    a_debit_goes_back_twice(false, true).await
}

async fn taken(w: &World) -> Result<usize> {
    Ok(w.book().await?.charges.iter().filter(|c| c.state == State::Taken).count())
}

/// A charge was saved and its question never came to the provider. Then the card may not be charged any more, so
/// asking again must not take the money.
async fn a_question_that_never_arrived(mut w: World) -> Result<()> {
    w.next(0, vec![Next::LoseRequest; 3]).await?;
    w.bill().await?;
    let payment = w.payment(0).await?["id"].as_str().unwrap_or_default().to_string();
    ensure!(taken(&w).await? == 0 && w.is_open(&payment).await?, "Harbor knows how it ended, so this story shows nothing");
    w.remove_card(0).await?;
    regular_work_twice(&mut w).await?;
    ensure!(taken(&w).await? == 0, "the card was removed, and asking what became of the charge took the money");
    w.live_on(2, true).await?;
    w.a_person_ends_the_others().await?;
    ensure!(!w.is_open(&payment).await?, "the charge still has no end");
    ensure!(w.owes(0).await? == PRICE, "one month is owed, and Harbor says {}", w.owes(0).await?);
    ensure!(taken(&w).await? == 0, "the card was removed, and charged");
    w.proven().await
}

#[tokio::test]
async fn a_question_that_never_arrived_takes_nothing_from_a_card_that_was_removed() -> Result<()> {
    a_question_that_never_arrived(World::open(vec![Member::card()]).await?).await
}

#[tokio::test]
async fn a_question_that_never_arrived_takes_nothing_from_a_removed_card_at_stripe() -> Result<()> {
    a_question_that_never_arrived(World::open_with_stripe(vec![Member::card()]).await?).await
}
