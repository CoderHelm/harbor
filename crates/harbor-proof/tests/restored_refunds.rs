//! After the database of an earlier day was put back, it does not know what was given back or disputed since then. No money
//! goes back a second time without a person who has read that, and in the end both books say the same.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::world::{Member, PRICE, World};

const PART: i64 = 4_000;
const LOCKER: i64 = 2_500;

async fn march_is_paid(at_stripe: bool) -> Result<(World, String)> {
    let one = vec![Member::card()];
    let mut w = if at_stripe { World::open_with_stripe(one).await? } else { World::open(one).await? };
    w.bill().await?;
    w.deliver().await?;
    let payment = w.payment(0).await?["id"].as_str().context("nothing was paid")?.to_string();
    Ok((w, payment))
}

/// Gives this much of a payment back. Gives Harbor's number for it.
async fn gives_back(w: &mut World, payment: &str, amount: i64) -> Result<String> {
    let said = w.wants_to_give_back(payment, amount, None).await?.done()?;
    w.deliver().await?;
    ensure!(w.went_back().await? == [amount], "{amount} was to go back once, so this story shows nothing: {:?}", w.went_back().await?);
    Ok(said["refunds"][0]["id"].as_str().context("the refund has no number")?.to_string())
}

/// Nobody presses anything for some nights, in which the steps of a debt would come. No card is charged, and nothing goes back.
async fn nothing_moves(w: &mut World) -> Result<()> {
    let before = (w.times_taken().await?, w.went_back().await?);
    w.an_hour_goes_by().await?;
    w.days(4).await?;
    let now = (w.times_taken().await?, w.went_back().await?);
    ensure!(now == before, "nobody pressed anything, and money moved: {before:?} became {now:?}");
    Ok(())
}

/// March was paid before the copy, and a part of it went back after that.
async fn a_part_went_back_since_the_copy(at_stripe: bool) -> Result<()> {
    let (mut w, payment) = march_is_paid(at_stripe).await?;
    w.is_copied().await?;
    let refund = gives_back(&mut w, &payment, PART).await?;
    w.it_is_said(12)?;
    w.is_put_back().await?;
    w.is_warned_before_a_refund(&payment, PART).await?;
    nothing_moves(&mut w).await?;
    w.a_person_is_told().await?;
    w.harbor_has_read_all().await?;
    w.a_person_lets_it_go_on().await?;
    let known = w.the_refund_is_known_or_named(&payment, &refund, PART).await?;
    ensure!(known || !at_stripe, "the provider lists the refund, and Harbor does not have it");
    if !known {
        w.is_warned_before_a_refund(&payment, PART).await?;
        w.a_person_answers_for_all().await?;
        ensure!(w.the_refund_is_known_or_named(&payment, &refund, PART).await?, "a person said that it went back, and Harbor does not have it");
    }
    nothing_moves(&mut w).await
}

#[tokio::test]
async fn a_part_that_went_back_since_the_copy_does_not_go_back_again() -> Result<()> {
    a_part_went_back_since_the_copy(false).await
}

#[tokio::test]
async fn a_part_that_went_back_since_the_copy_does_not_go_back_again_at_stripe() -> Result<()> {
    a_part_went_back_since_the_copy(true).await
}

/// Nothing went back since the copy. Somebody who has read the warning gives money back, once.
#[tokio::test]
async fn whoever_has_read_the_warning_gives_money_back_once() -> Result<()> {
    let (mut w, payment) = march_is_paid(false).await?;
    w.is_copied().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    w.deliver().await?;
    w.it_is_said(12)?;
    w.is_put_back().await?;
    w.an_hour_goes_by().await?;
    let yes = w.is_warned_before_a_refund(&payment, PART).await?;
    w.wants_to_give_back(&payment, PART, Some(&yes)).await?.done()?;
    w.deliver().await?;
    w.days(1).await?;
    ensure!(w.went_back().await? == [PART], "somebody said yes once, and {:?} went back", w.went_back().await?);
    ensure!(w.the_refund_is_known_or_named(&payment, "", PART).await?, "Harbor does not have the refund it has just made");
    Ok(())
}

/// The request for a refund got lost before the copy, so Harbor would send it again by itself. It waits until a person lets
/// Harbor go on, and goes back once at most.
#[tokio::test]
async fn a_refund_that_got_lost_waits_as_well() -> Result<()> {
    let (mut w, payment) = march_is_paid(false).await?;
    w.bank(Event::RefundsLost { many: 100, done: false }).await?;
    w.wants_to_give_back(&payment, PART, None).await?.done()?;
    ensure!(w.went_back().await?.is_empty(), "the refund was to get lost, so this story shows nothing");
    w.is_copied().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    w.deliver().await?;
    w.it_is_said(12)?;
    w.is_put_back().await?;
    w.bank(Event::RefundsLost { many: 0, done: true }).await?;
    for _ in 0..3 {
        w.an_hour_goes_by().await?;
    }
    w.a_person_is_told().await?;
    ensure!(w.went_back().await?.is_empty(), "nobody has looked yet, and Harbor gave back {:?} by itself", w.went_back().await?);
    w.a_person_lets_it_go_on().await?;
    w.days(2).await?;
    let back = w.went_back().await?;
    ensure!(back.is_empty() || back == [PART], "one refund was asked for, and {back:?} went back");
    Ok(())
}

/// A locker was paid after the copy, and a part of that went back. The payment is never booked as if all of it were still there.
async fn a_payment_and_its_refund_since_the_copy(at_stripe: bool) -> Result<()> {
    let (mut w, _) = march_is_paid(at_stripe).await?;
    w.is_copied().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    let payment = w.charge(0, LOCKER, Some(&locker)).await?.done()?["id"].as_str().context("the payment has no number")?.to_string();
    w.deliver().await?;
    let refund = gives_back(&mut w, &payment, 1_000).await?;
    w.it_is_said(12)?;
    w.is_put_back().await?;
    w.an_hour_goes_by().await?;
    w.harbor_has_read_all().await?;
    w.a_person_lets_it_go_on().await?;
    if !at_stripe {
        w.a_person_answers_for_all().await?;
    }
    ensure!(w.the_refund_is_known_or_named(&payment, &refund, 1_000).await?, "what became of the refund was said, and Harbor does not have it");
    nothing_moves(&mut w).await?;
    ensure!(w.times_taken().await? == 2, "two payments were made, and the provider took {}", w.times_taken().await?);
    Ok(())
}

#[tokio::test]
async fn a_payment_since_the_copy_is_booked_with_what_went_back_of_it() -> Result<()> {
    a_payment_and_its_refund_since_the_copy(false).await
}

#[tokio::test]
async fn a_payment_since_the_copy_is_booked_with_what_went_back_of_it_at_stripe() -> Result<()> {
    a_payment_and_its_refund_since_the_copy(true).await
}

/// The payments can be read and the refunds cannot. Nobody lets Harbor go on with half of it.
#[tokio::test]
async fn nobody_goes_on_before_the_refunds_were_read_at_stripe() -> Result<()> {
    let (mut w, payment) = march_is_paid(true).await?;
    w.is_copied().await?;
    let refund = gives_back(&mut w, &payment, PART).await?;
    w.it_is_said(12)?;
    w.bank(Event::RefundsUnread(true)).await?;
    w.is_put_back().await?;
    w.an_hour_goes_by().await?;
    w.nobody_can_let_it_go_on().await?;
    w.bank(Event::RefundsUnread(false)).await?;
    w.a_person_lets_it_go_on().await?;
    ensure!(w.the_refund_is_known_or_named(&payment, &refund, PART).await?, "the provider lists the refund, and Harbor does not have it");
    Ok(())
}

/// The member disputed March after the copy, and Harbor had heard of it. Now it has not. The card is left alone, March does not
/// go back as well, and the dispute is found again.
async fn a_dispute_since_the_copy(at_stripe: bool) -> Result<()> {
    let (mut w, payment) = march_is_paid(at_stripe).await?;
    let taken = w.last_taken(0).await?;
    w.is_copied().await?;
    w.bank(Event::Chargeback { payment: taken, reason: if at_stripe { "fraudulent" } else { "10.4 Other fraud" }.into() }).await?;
    w.deliver().await?;
    let disputes =
        async |w: &World| Ok::<_, anyhow::Error>(w.get(&format!("/v1/payments/{payment}")).await?["disputes"].as_array().cloned().unwrap_or_default());
    ensure!(disputes(&w).await?.len() == 1, "Harbor was to know of the dispute, so this story shows nothing");
    w.it_is_said(12)?;
    w.is_put_back().await?;
    w.is_warned_before_a_refund(&payment, PRICE).await?;
    if !at_stripe {
        w.bank(Event::DisputeReport).await?;
        w.deliver().await?;
    }
    nothing_moves(&mut w).await?;
    if at_stripe {
        w.harbor_has_read_all().await?;
    } else {
        w.somebody_has_to_look_for_disputes().await?;
    }
    w.a_person_lets_it_go_on().await?;
    nothing_moves(&mut w).await?;
    let there = disputes(&w).await?;
    ensure!(there.len() == 1 && there[0]["state"] == "open" && there[0]["amount_minor"] == PRICE, "one dispute over {PRICE} is open, and Harbor has {there:?}");
    Ok(())
}

#[tokio::test]
async fn a_dispute_since_the_copy_is_found_again() -> Result<()> {
    a_dispute_since_the_copy(false).await
}

#[tokio::test]
async fn a_dispute_since_the_copy_is_found_again_at_stripe() -> Result<()> {
    a_dispute_since_the_copy(true).await
}

/// Towels were sold before the copy and brought back after it. The desk does not pay for them again without a word.
#[tokio::test]
async fn what_was_brought_back_to_the_desk_since_the_copy_is_not_paid_for_again() -> Result<()> {
    let (mut w, _) = march_is_paid(false).await?;
    w.gives_credit_for(0, 0, 500).await?;
    let sold = [(w.sells_a_towel(500, None).await?, None), (w.sells_a_towel(500, Some(0)).await?, Some(0))];
    let kept = w.sells_a_towel(700, None).await?;
    ensure!(w.credit_of(0).await? == 0, "the towel was paid with credit, and the credit is still there");
    w.is_copied().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    w.deliver().await?;
    for (sale, credit) in &sold {
        w.takes_the_towel_back(sale, *credit, None).await?.done()?;
    }
    w.it_is_said(12)?;
    w.is_put_back().await?;
    w.an_hour_goes_by().await?;
    for (sale, credit) in &sold {
        let said = w.takes_the_towel_back(sale, *credit, None).await?;
        let field = said.body["field"].as_str().unwrap_or_default();
        ensure!(said.status == 422 && field == "despite_restore", "GIVEN BACK without a word about the restore: {} {}", said.status, said.body);
        ensure!(w.credit_of(0).await? == 0, "the return was refused, and the credit came back all the same");
        w.takes_the_towel_back(sale, *credit, Some(field)).await?.done()?;
        let more = w.takes_the_towel_back(sale, *credit, Some(field)).await?;
        ensure!(more.status == 409 || more.status == 403, "one towel was sold, and it came back twice: {} {}", more.status, more.body);
    }
    ensure!(w.credit_of(0).await? == 500, "the credit came back once, and {} is there", w.credit_of(0).await?);
    w.harbor_has_read_all().await?;
    w.a_person_lets_it_go_on().await?;
    w.takes_the_towel_back(&kept, None, None).await?.done().context("Harbor goes on, and the desk is still asked about the restore")?;
    Ok(())
}
