//! News of a provider that never arrived, arrived twice, or that Harbor cannot act on. It is found in the provider's own
//! lists and reports, counts once whichever way it comes, and until a person has looked the card is not charged by itself.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::world::{Member, PRICE, World, causes_between};
use serde_json::{Value, json};

/// One member has paid March.
async fn march_is_paid(at_stripe: bool) -> Result<(World, String)> {
    let one = vec![Member::card()];
    let mut w = if at_stripe { World::open_with_stripe(one).await? } else { World::open(one).await? };
    w.bill().await?;
    let payment = w.last_taken(0).await?;
    ensure!(w.owes(0).await? == 0, "March was to be paid");
    Ok((w, payment))
}

fn disputed(payment: &str, at_stripe: bool) -> Event {
    Event::Chargeback { payment: payment.into(), reason: if at_stripe { "fraudulent" } else { "10.4 Other fraud" }.into() }
}

/// What happened since the last time is only found where the provider keeps it: in its lists, or in its report.
async fn is_found(w: &mut World, at_stripe: bool) -> Result<()> {
    if at_stripe {
        return w.nights_without_word(1).await;
    }
    w.bank(Event::DisputeReport).await?;
    w.deliver().await.map(drop)
}

/// The disputes Harbor has for what a member paid first.
async fn disputes(w: &World) -> Result<Vec<Value>> {
    let first = w.payments(0).await?.first().and_then(|p| p["id"].as_str().map(String::from)).context("nothing was paid")?;
    let payment = w.get(&format!("/v1/payments/{first}")).await?;
    Ok(payment["disputes"].as_array().cloned().unwrap_or_default())
}

async fn is_open_once(w: &World) -> Result<()> {
    let there = disputes(w).await?;
    ensure!(there.len() == 1 && there[0]["state"] == "open" && there[0]["amount_minor"] == PRICE, "one dispute over {PRICE} is open, and Harbor has {there:?}");
    Ok(())
}

/// The first of April comes, and the card is asked for nothing.
async fn april_waits(mut w: World) -> Result<()> {
    w.until("2031-04-01", true).await?;
    w.bill().await?;
    ensure!(w.times_taken_from(0).await? == 1, "the card was charged by itself after its holder had questioned a payment");
    w.proven().await
}

async fn nobody_told_of_a_dispute(at_stripe: bool) -> Result<()> {
    let (mut w, payment) = march_is_paid(at_stripe).await?;
    w.bank(disputed(&payment, at_stripe)).await?;
    w.bank(Event::NoticesLost).await?;
    ensure!(disputes(&w).await?.is_empty(), "Harbor knows of it already, so this story shows nothing");
    is_found(&mut w, at_stripe).await?;
    is_open_once(&w).await?;
    w.bar(0, "the member disputed a charge on it")?;
    april_waits(w).await
}

#[tokio::test]
async fn a_dispute_that_only_the_report_names_holds_the_card() -> Result<()> {
    nobody_told_of_a_dispute(false).await
}

#[tokio::test]
async fn a_dispute_that_only_the_list_names_holds_the_card_at_stripe() -> Result<()> {
    nobody_told_of_a_dispute(true).await
}

async fn nobody_told_of_a_report_of_fraud(at_stripe: bool) -> Result<()> {
    let (mut w, payment) = march_is_paid(at_stripe).await?;
    w.bank(Event::FraudReported { payment }).await?;
    w.bank(Event::NoticesLost).await?;
    is_found(&mut w, at_stripe).await?;
    w.bar(0, "the holder of the card reported fraud")?;
    let held = w.to_decide(0).await?;
    ensure!(held.iter().any(|f| f["kind"] == "fraud_report"), "nobody is told of the report of fraud: {held:?}");
    ensure!(w.owes(0).await? == 0, "no money moved with it, and they owe {}", w.owes(0).await?);
    april_waits(w).await
}

#[tokio::test]
async fn a_fraud_that_only_the_report_names_holds_the_card() -> Result<()> {
    nobody_told_of_a_report_of_fraud(false).await
}

#[tokio::test]
async fn a_fraud_that_only_the_list_names_holds_the_card_at_stripe() -> Result<()> {
    nobody_told_of_a_report_of_fraud(true).await
}

/// The money came back, and nobody said so. They owe nothing then, and are asked for nothing.
async fn nobody_told_that_it_was_won(at_stripe: bool) -> Result<()> {
    let (mut w, payment) = march_is_paid(at_stripe).await?;
    w.bank(disputed(&payment, at_stripe)).await?;
    w.bar(0, "the member disputed a charge on it")?;
    w.deliver().await?;
    is_open_once(&w).await?;
    w.bank(Event::DisputeWon { payment }).await?;
    w.bank(Event::NoticesLost).await?;
    is_found(&mut w, at_stripe).await?;
    let there = disputes(&w).await?;
    ensure!(there.len() == 1 && there[0]["state"] == "won", "the dispute was won, and Harbor has {there:?}");
    ensure!(w.owes(0).await? == 0, "the money is with the club again, and they owe {}", w.owes(0).await?);
    w.days(8).await?;
    w.proven().await
}

#[tokio::test]
async fn a_dispute_that_was_won_is_found_in_the_report() -> Result<()> {
    nobody_told_that_it_was_won(false).await
}

#[tokio::test]
async fn a_dispute_that_was_won_is_found_in_the_list_at_stripe() -> Result<()> {
    nobody_told_that_it_was_won(true).await
}

/// The same dispute is in a notice and in a report or list, in either order. It is one dispute. Nobody owes anything while it
/// is open, and once it is lost the month is owed one time.
async fn is_heard_twice(at_stripe: bool, notice_first: bool) -> Result<()> {
    let (mut w, payment) = march_is_paid(at_stripe).await?;
    w.bank(disputed(&payment, at_stripe)).await?;
    w.bar(0, "the member disputed a charge on it")?;
    if notice_first {
        w.deliver().await?;
        is_open_once(&w).await?;
        is_found(&mut w, at_stripe).await?;
    } else {
        w.bank(Event::NoticesWait(true)).await?;
        is_found(&mut w, at_stripe).await?;
        is_open_once(&w).await?;
        w.bank(Event::NoticesWait(false)).await?;
        w.deliver().await?;
    }
    is_open_once(&w).await?;
    ensure!(w.owes(0).await? == 0, "the dispute is not over, and they owe {}", w.owes(0).await?);
    w.bank(Event::DisputeLost { payment }).await?;
    w.deliver().await?;
    // What says that it was opened comes once more, now that it is over.
    if at_stripe {
        is_found(&mut w, at_stripe).await?;
    } else {
        w.bank(Event::DisputesOfTheMonth).await?;
        w.deliver().await?;
    }
    let there = disputes(&w).await?;
    ensure!(there.len() == 1 && there[0]["state"] == "lost", "the dispute was lost, and Harbor has {there:?}");
    ensure!(w.owes(0).await? == PRICE, "they owe March once, and Harbor says {}", w.owes(0).await?);
    w.proven().await
}

#[tokio::test]
async fn a_dispute_in_a_notice_and_then_in_the_report_counts_once() -> Result<()> {
    is_heard_twice(false, true).await
}

#[tokio::test]
async fn a_dispute_in_the_report_and_then_in_a_notice_counts_once() -> Result<()> {
    is_heard_twice(false, false).await
}

#[tokio::test]
async fn a_dispute_in_a_notice_and_then_in_the_list_counts_once_at_stripe() -> Result<()> {
    is_heard_twice(true, true).await
}

#[tokio::test]
async fn a_dispute_in_the_list_and_then_in_a_notice_counts_once_at_stripe() -> Result<()> {
    is_heard_twice(true, false).await
}

/// A refund did not reach the member, and the notice of that is lost. The club has the money, so it is theirs to use again.
#[tokio::test]
async fn a_refund_that_came_back_is_found_in_the_list_at_stripe() -> Result<()> {
    let (mut w, _) = march_is_paid(true).await?;
    let payment = w.payment(0).await?["id"].as_str().context("nothing was paid")?.to_string();
    ensure!(w.refund(0, &payment, false).await?, "the refund was refused");
    w.deliver().await?;
    w.bank(Event::RefundFails { refund: w.last_refund().await?, told: true }).await?;
    w.bank(Event::NoticesLost).await?;
    w.nights_without_word(1).await?;
    let now = w.get(&format!("/v1/payments/{payment}")).await?;
    ensure!(now["refunds"][0]["state"] == "failed", "the refund came back, and Harbor has {}", now["refunds"]);
    w.proven().await
}

/// The provider says something about a payment that no documentation speaks of. The card waits, somebody is told every
/// night, and once a person has looked, the month is charged once.
#[tokio::test]
async fn news_nobody_understands_holds_the_card_until_a_person_has_looked() -> Result<()> {
    const ALARM: &str = "news about a payment that could not be read";
    let (mut w, payment) = march_is_paid(false).await?;
    w.until("2031-03-31", true).await?;
    w.bank(Event::SomethingNew { payment }).await?;
    w.deliver().await?;
    let held = w.to_decide(0).await?;
    ensure!(held.len() == 1 && held[0]["kind"] == "news", "the provider said something about a payment, and nobody is told: {held:?}");
    ensure!(w.owes(0).await? == 0, "nobody knows what it means, and they owe {}", w.owes(0).await?);
    causes_between(ALARM, 1, 6)?;
    w.grumbles = &[ALARM];
    w.days(1).await?;
    w.bill().await?;
    ensure!(w.times_taken_from(0).await? == 1, "the card was charged by itself before anybody had looked");
    ensure!(!w.has_no_debt(0).await? || !w.to_decide(0).await?.is_empty(), "April waits, and nobody is told");
    let about = held[0]["payment_id"].as_str().context("what is held back names no payment")?;
    w.at_the_desk(&format!("/v1/billing/failures/{about}"), json!({ "action": "allow", "reason": "The provider explained it" })).await?.done()?;
    w.grumbles = &[];
    w.days(8).await?;
    ensure!(w.times_taken_from(0).await? == 2, "a person has looked, and April was not charged once");
    w.rest().await?;
    w.proven().await
}
