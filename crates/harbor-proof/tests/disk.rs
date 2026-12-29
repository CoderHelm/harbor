//! The store fails while Harbor sends an email. What surely never left goes later, and what may have left never goes twice.

use std::time::Duration;

use anyhow::{Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::world::{Member, World, causes_between};

/// The staff are told by email that a payment is disputed. The email could not be written down, so it surely never left, and it
/// goes once that is possible again.
#[tokio::test]
async fn an_email_that_could_not_be_written_on_a_disk_goes_out_later() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::Chargeback { payment, reason: "13.1 Not provided".into() }).await?;
    w.bar(0, "the member disputed a charge on it")?;
    w.no_mail_can_be_written(true)?;
    // Harbor may try again while the folder still takes nothing.
    causes_between("could not store a file", 1, 12)?;
    w.deliver().await?;
    let of_the_dispute = async |w: &World| {
        let mut mail = w.kept_mail().await?;
        mail.retain(|(kind, _, _)| kind == "staff_dispute");
        anyhow::Ok(mail)
    };
    for _ in 0..200 {
        if of_the_dispute(&w).await?.iter().any(|(_, state, _)| !state.starts_with("waiting")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let tried = of_the_dispute(&w).await?;
    w.no_mail_can_be_written(false)?;
    ensure!(!tried.is_empty() && tried.iter().all(|(_, _, whole)| !whole), "an email was kept or none begun, so this story shows nothing: {tried:?}");
    w.minutes(20)?;
    // Harbor looks every ten seconds.
    tokio::time::sleep(Duration::from_secs(25)).await;
    let now = of_the_dispute(&w).await?;
    ensure!(now.iter().all(|(_, _, whole)| *whole), "an email never left, and Harbor does not send it again: {tried:?}, and now {now:?}");
    w.proven().await
}

/// The email is stored on its way out, and the store says that something went wrong. With `late` the function that sends it
/// comes only hours later, to everything it was told of. Gives whether there is such a function.
async fn no_clear_answer(late: bool) -> Result<bool> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::Chargeback { payment, reason: "13.1 Not provided".into() }).await?;
    w.bar(0, "the member disputed a charge on it")?;
    if late {
        w.mail_is_sent_late(true)?;
    }
    w.mail_is_stored_without_a_clear_answer(true).await?;
    // On AWS the queue may hand the job over again.
    causes_between("could not store a file", 1, 6)?;
    w.deliver().await?;
    tokio::time::sleep(Duration::from_secs(20)).await;
    w.mail_is_stored_without_a_clear_answer(false).await?;
    let first = w.mail_that_left("staff_dispute").await?;
    ensure!(first.is_empty() == late, "when it is late: {late}, and this left at once, so this story shows nothing: {first:?}");
    // Longer than Harbor waits for a word about it, and longer than before any second try.
    for minutes in [20, 60, 180] {
        w.minutes(minutes)?;
        w.nightly().await?;
        tokio::time::sleep(Duration::from_secs(12)).await;
        let now = w.mail_that_left("staff_dispute").await?;
        ensure!(now == first, "after {minutes} minutes more the email left again: {first:?}, and now {now:?}");
    }
    if late {
        w.mail_is_sent_late(false)?;
        w.minutes(20)?;
        w.nightly().await?;
    }
    let mut left = w.mail_that_left("staff_dispute").await?;
    let times = left.len();
    left.dedup();
    let mail = w.kept_mail().await?;
    let of_the_dispute: Vec<_> = mail.iter().filter(|(kind, _, _)| kind == "staff_dispute").collect();
    ensure!(!of_the_dispute.is_empty() && times == of_the_dispute.len() && left.len() == times, "each of them leaves once: {left:?}, {mail:?}");
    ensure!(of_the_dispute.iter().all(|(_, state, _)| state.starts_with("unsure") || state.starts_with("sent ")), "nobody can say how it ended: {mail:?}");
    let on_aws = w.cloud().is_some();
    w.proven().await?;
    Ok(on_aws)
}

/// It may have left, so it never goes a second time, and it does not say that it waits.
#[tokio::test]
async fn an_email_the_store_gave_no_clear_answer_about_is_never_sent_twice() -> Result<()> {
    if no_clear_answer(false).await? {
        no_clear_answer(true).await?;
    }
    Ok(())
}
