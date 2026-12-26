//! A bill was written off, and somebody takes it off after all. A credit note takes what is open first, then what was
//! written off, and only then what was paid. So only money that came in can become credit.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Event, Next};
use harbor_proof::fee::FEE;
use harbor_proof::world::{Member, PRICE, World};
use harbor_proof::written_off::Stands;
use serde_json::json;

const PAID: i64 = 2_900;
const GIVEN_UP: i64 = PRICE - PAID;

fn even(credit: i64) -> Stands {
    Stands { owes: 0, credit, written_off: 0 }
}

/// A month whose card was refused. They paid this much of it, and the club wrote off the rest.
async fn a_month_written_off(paid: i64) -> Result<(World, String)> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    let bill = w.bill_for(0).await?;
    if paid > 0 {
        w.charge(0, paid, Some(&bill)).await?.done()?;
        w.deliver().await?;
    }
    w.writes_off(0).await?;
    ensure!(w.stands(0).await? == Stands { owes: 0, credit: 0, written_off: PRICE - paid }, "they stand at {:?}", w.stands(0).await?);
    Ok((w, bill))
}

async fn all_is_taken_off(mut w: World, bill: &str, credit: i64) -> Result<()> {
    w.takes_off(0, bill, None).await?.done()?;
    assert_eq!(w.stands(0).await?, even(credit), "all of the bill was taken off");
    w.proven().await
}

#[tokio::test]
async fn a_bill_nobody_paid_gives_no_credit() -> Result<()> {
    let (w, bill) = a_month_written_off(0).await?;
    all_is_taken_off(w, &bill, 0).await
}

#[tokio::test]
async fn only_what_was_paid_becomes_credit() -> Result<()> {
    let (w, bill) = a_month_written_off(PAID).await?;
    all_is_taken_off(w, &bill, PAID).await
}

#[tokio::test]
async fn what_was_written_off_comes_off_before_what_was_paid() -> Result<()> {
    let (mut w, bill) = a_month_written_off(PAID).await?;
    w.takes_off(0, &bill, Some(5_000)).await?.done()?;
    assert_eq!(w.stands(0).await?, Stands { owes: 0, credit: 0, written_off: GIVEN_UP - 5_000 }, "a part of the bill was taken off");
    all_is_taken_off(w, &bill, PAID).await
}

/// They pay after all. It pays no bill, so it is theirs already, and the credit note adds nothing to it.
#[tokio::test]
async fn money_that_came_after_the_write_off_is_not_given_twice() -> Result<()> {
    let (mut w, bill) = a_month_written_off(0).await?;
    w.brings_more_than_owed(0, PRICE).await?;
    it_is_theirs_once(w, &bill).await
}

async fn it_is_theirs_once(w: World, bill: &str) -> Result<()> {
    let now = w.stands(0).await?;
    ensure!(now.credit == PRICE && now.owes == 0, "money came that no bill needs, and they stand at {now:?}");
    all_is_taken_off(w, bill, PRICE).await
}

/// Nobody can refuse it, because it is in the bank.
#[tokio::test]
async fn a_wire_that_came_after_the_write_off_is_not_given_twice() -> Result<()> {
    let (mut w, bill) = a_month_written_off(0).await?;
    w.sends_a_wire(0, PRICE).await?;
    it_is_theirs_once(w, &bill).await
}

/// The provider had taken it before the write off, and says so only afterwards.
#[tokio::test]
async fn a_charge_that_is_known_after_the_write_off_is_not_given_twice() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    let bill = w.bill_for(0).await?;
    w.goes_silent(0, true).await?;
    w.charge(0, PRICE, Some(&bill)).await?.done()?;
    w.writes_off(0).await?;
    let open = w.payments(0).await?.iter().any(|p| p["state"] == "sent" || p["state"] == "unknown");
    ensure!(open, "Harbor knew how the charge ended before the write off, so this story shows nothing");
    w.speaks(0).await?;
    w.deliver().await?;
    it_is_theirs_once(w, &bill).await
}

/// Nobody can say yet whether what they paid stays. All of the bill cannot come off now, only what was given up on.
async fn is_told_to_wait(w: &mut World, bill: &str, why: &str) -> Result<()> {
    let before = w.stands(0).await?;
    let said = w.takes_off(0, bill, None).await?;
    ensure!(said.status == 409, "the money they paid may still go, and staff were answered {}: {}", said.status, said.body);
    ensure!(said.body.to_string().contains("100.00"), "100.00 can come off now, and staff read {}", said.body);
    assert_eq!(w.stands(0).await?, before, "it was refused, and something changed all the same");
    let shown = w.get(&format!("/v1/invoices/{bill}")).await?;
    ensure!(shown["can_come_off_minor"] == GIVEN_UP, "{GIVEN_UP} can come off now, and the bill shows {}", shown["can_come_off_minor"]);
    for field in ["disputed_minor", "going_back_minor"] {
        let there = if field == why { PAID } else { 0 };
        ensure!(shown[field] == there, "the bill has to show {there} as {field}, and shows {}", shown[field]);
    }
    Ok(())
}

async fn a_disputed_part(won: bool) -> Result<()> {
    let (mut w, bill) = a_month_written_off(PAID).await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::Chargeback { payment: payment.clone(), reason: "10.4 Other fraud".into() }).await?;
    w.deliver().await?;
    is_told_to_wait(&mut w, &bill, "disputed_minor").await?;
    w.bank(if won { Event::DisputeWon { payment } } else { Event::DisputeLost { payment } }).await?;
    w.deliver().await?;
    all_is_taken_off(w, &bill, if won { PAID } else { 0 }).await
}

#[tokio::test]
async fn a_dispute_that_is_won_leaves_what_was_paid_as_credit() -> Result<()> {
    a_disputed_part(true).await
}

#[tokio::test]
async fn a_dispute_that_is_lost_leaves_no_credit() -> Result<()> {
    a_disputed_part(false).await
}

/// What staff are told can come off now does come off, and what they paid follows once the dispute is over.
#[tokio::test]
async fn what_was_given_up_on_comes_off_during_a_dispute() -> Result<()> {
    let (mut w, bill) = a_month_written_off(PAID).await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::Chargeback { payment: payment.clone(), reason: "10.4 Other fraud".into() }).await?;
    w.deliver().await?;
    w.takes_off(0, &bill, Some(GIVEN_UP)).await?.done()?;
    let now = w.stands(0).await?;
    ensure!((now.credit, now.written_off) == (0, 0), "only what was written off was taken off, and they stand at {now:?}");
    w.bank(Event::DisputeWon { payment }).await?;
    w.deliver().await?;
    all_is_taken_off(w, &bill, PAID).await
}

async fn a_refund_on_its_way(arrives: bool) -> Result<()> {
    let (mut w, bill) = a_month_written_off(PAID).await?;
    let all = w.payments(0).await?;
    let paid = all.iter().find(|p| p["state"] == "paid").and_then(|p| p["id"].as_str()).context("nothing is paid")?;
    let body = json!({ "reason": "Asked at the desk", "owes_less": false });
    w.at_the_desk(&format!("/v1/payments/{paid}/refunds"), body).await?.done()?;
    // The provider's word on it is not delivered yet.
    is_told_to_wait(&mut w, &bill, "going_back_minor").await?;
    w.deliver().await?;
    if !arrives {
        w.bank(Event::RefundFails { refund: w.last_refund().await?, told: true }).await?;
        w.deliver().await?;
    }
    all_is_taken_off(w, &bill, if arrives { 0 } else { PAID }).await
}

#[tokio::test]
async fn a_refund_that_arrives_leaves_no_credit() -> Result<()> {
    a_refund_on_its_way(true).await
}

#[tokio::test]
async fn a_refund_that_fails_leaves_what_was_paid_as_credit() -> Result<()> {
    a_refund_on_its_way(false).await
}

/// A month and a fee for a class on one bill.
const BOTH: i64 = PRICE + FEE;
/// Less than the fee, so that letting it go reaches into what was paid.
const A_LITTLE: i64 = 500;

/// Their card was refused. They paid all but this of the bill later, and the club wrote that off.
async fn a_fee_and_written_off(missed: bool, given_up: i64) -> Result<(World, String, String)> {
    let mut w = World::open(vec![Member::card()]).await?;
    let booking = w.owes_a_fee(0, missed).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    let run = w.bill().await?;
    let bill = w.bill_for(0).await?;
    ensure!(w.stands(0).await?.owes == BOTH, "the month and the fee were to be on one bill, and they stand at {:?}", w.stands(0).await?);
    if given_up < BOTH {
        w.charge(0, BOTH - given_up, Some(&bill)).await?.done()?;
        w.deliver().await?;
    }
    w.writes_off(0).await?;
    assert_eq!(w.stands(0).await?, Stands { owes: 0, credit: 0, written_off: given_up });
    Ok((w, booking, run))
}

/// Whoever presses once more gets a refusal, and nothing moves.
async fn it_goes_only_once(w: World, booking: &str, stands: Stands) -> Result<()> {
    assert_eq!(w.stands(0).await?, stands, "the fee was let go");
    let again = w.lets_the_fee_go(booking).await?;
    ensure!(again.status == 409, "the fee is off the bill already, and staff were answered {}: {}", again.status, again.body);
    assert_eq!(w.stands(0).await?, stands, "the fee was let go already, and something changed all the same");
    w.proven().await
}

#[tokio::test]
async fn a_no_show_fee_nobody_paid_gives_no_credit() -> Result<()> {
    let (mut w, booking, _) = a_fee_and_written_off(true, BOTH).await?;
    w.the_fee_is_off(0, &booking, FEE).await?;
    it_goes_only_once(w, &booking, Stands { owes: 0, credit: 0, written_off: PRICE }).await
}

#[tokio::test]
async fn a_late_cancel_fee_becomes_credit_only_where_it_was_paid() -> Result<()> {
    let (mut w, booking, _) = a_fee_and_written_off(false, A_LITTLE).await?;
    w.the_fee_is_off(0, &booking, A_LITTLE).await?;
    it_goes_only_once(w, &booking, even(FEE - A_LITTLE)).await
}

#[tokio::test]
async fn a_late_cancel_fee_that_was_paid_becomes_credit_once() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let booking = w.owes_a_fee(0, false).await?;
    w.bill().await?;
    assert_eq!(w.stands(0).await?, even(0), "the run was to charge the month and the fee");
    w.the_fee_is_off(0, &booking, 0).await?;
    it_goes_only_once(w, &booking, even(FEE)).await
}

/// The bank may still take back what they paid. The fee is let go now, and comes off once that is settled.
async fn a_fee_in_dispute(given_up: i64, won: bool) -> Result<()> {
    let (mut w, booking, run) = if given_up > 0 {
        a_fee_and_written_off(false, given_up).await?
    } else {
        let mut w = World::open(vec![Member::card()]).await?;
        let booking = w.owes_a_fee(0, false).await?;
        let run = w.bill().await?;
        (w, booking, run)
    };
    let payment = w.last_taken(0).await?;
    w.bank(Event::Chargeback { payment: payment.clone(), reason: "10.4 Other fraud".into() }).await?;
    w.deliver().await?;

    let before = w.stands(0).await?;
    let said = w.lets_the_fee_go(&booking).await?.done()?;
    ensure!(said["credit_note_id"].is_null(), "what they paid may still go, and it became credit: {said}");
    ensure!(said["waits"].as_str().is_some_and(|why| why.contains("dispute")), "staff have to read what it waits for, and read {said}");
    assert_eq!(w.stands(0).await?, before, "the fee waits, and the bill changed all the same");
    let listed = w.fee_to_give_back(0, &booking).await?.context("the fee is let go and still on the bill, and nobody is told")?;
    ensure!(listed["amount_minor"] == FEE && listed["waits"].is_string(), "the page of the payer says {listed}");
    ensure!(w.is_in_the_check(&run, &booking).await?, "the check of the run does not list the fee that is to be given back");
    let again = w.lets_the_fee_go(&booking).await?;
    ensure!(again.status == 409, "it still waits, and staff who asked again were answered {}: {}", again.status, again.body);
    assert_eq!(w.stands(0).await?, before, "it was refused, and something changed all the same");

    w.bank(if won { Event::DisputeWon { payment } } else { Event::DisputeLost { payment } }).await?;
    w.deliver().await?;
    let listed = w.fee_to_give_back(0, &booking).await?.context("the dispute is over, and the fee is on no list any more")?;
    ensure!(listed["waits"].is_null(), "nothing stands in the way any more, and the page of the payer says {listed}");
    // Once the money went back, all of it is open, and the fee comes off that.
    let (before, stands) = if won { (given_up, even(FEE - given_up)) } else { (0, Stands { owes: PRICE - given_up, credit: 0, written_off: given_up }) };
    w.the_fee_is_off(0, &booking, before).await?;
    it_goes_only_once(w, &booking, stands).await
}

#[tokio::test]
async fn a_fee_waits_for_a_dispute_and_is_credit_once_it_is_won() -> Result<()> {
    a_fee_in_dispute(0, true).await
}

#[tokio::test]
async fn a_fee_waits_for_a_dispute_and_is_no_credit_once_it_is_lost() -> Result<()> {
    a_fee_in_dispute(0, false).await
}

#[tokio::test]
async fn a_fee_on_a_bill_written_off_in_part_waits_for_a_dispute_that_is_won() -> Result<()> {
    a_fee_in_dispute(A_LITTLE, true).await
}

#[tokio::test]
async fn a_fee_on_a_bill_written_off_in_part_waits_for_a_dispute_that_is_lost() -> Result<()> {
    a_fee_in_dispute(A_LITTLE, false).await
}

/// What nobody paid can come off at once, whatever happens to the rest.
#[tokio::test]
async fn a_fee_that_was_written_off_does_not_wait_for_a_dispute() -> Result<()> {
    let (mut w, booking, _) = a_fee_and_written_off(false, GIVEN_UP).await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::Chargeback { payment: payment.clone(), reason: "10.4 Other fraud".into() }).await?;
    w.deliver().await?;
    w.the_fee_is_off(0, &booking, FEE).await?;
    w.bank(Event::DisputeWon { payment }).await?;
    w.deliver().await?;
    it_goes_only_once(w, &booking, Stands { owes: 0, credit: 0, written_off: GIVEN_UP - FEE }).await
}
