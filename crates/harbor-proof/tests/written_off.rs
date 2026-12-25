//! A bill was written off, and somebody takes it off after all. A credit note takes what is open first, then what was
//! written off, and only then what was paid. So only money that came in can become credit.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Event, Next};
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
    ensure!(w.cash(0, PRICE).await?, "the desk could not take what they brought");
    let now = w.stands(0).await?;
    ensure!(now.credit == PRICE && now.owes == 0, "they brought money that no bill needs, and stand at {now:?}");
    all_is_taken_off(w, &bill, PRICE).await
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
