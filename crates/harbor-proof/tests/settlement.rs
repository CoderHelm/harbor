//! Lines of a settlement report that take money back or give it back after a payout. Two of them have a notice that is
//! off until a club asks for it, so the report may be the only word of them.

use anyhow::{Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::world::{Member, World};

/// A month is billed and paid out. The thirty days are not waited for, as another month would be billed in them.
async fn paid_out() -> Result<World> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.days(1).await?;
    w.payout().await?;
    Ok(w)
}

/// A bill is off again, its refund went out, and both are in payouts.
async fn refund_paid_out() -> Result<(World, String)> {
    let mut w = paid_out().await?;
    let payment = w.payment(0).await?["id"].as_str().unwrap_or_default().to_string();
    ensure!(w.refund(0, &payment, false).await?, "the refund was not asked for");
    w.deliver().await?;
    ensure!(w.last_refund_is(0).await? == "done", "the refund went out, and Harbor does not know");
    w.payout().await?;
    let refund = w.last_refund().await?;
    Ok((w, refund))
}

/// The next payout is made, and Harbor has some days to do what it does by itself.
async fn next_payout(w: &mut World) -> Result<()> {
    w.deliver().await?;
    w.days(1).await?;
    w.payout().await?;
    w.days(3).await
}

/// Harbor had it as paid. The payer is on a list, and nothing is charged before a person has decided.
async fn the_money_is_gone_again(told: bool, event: impl FnOnce(String) -> Event) -> Result<()> {
    let mut w = paid_out().await?;
    w.bank(event(w.last_taken(0).await?)).await?;
    next_payout(&mut w).await?;
    ensure!(!w.to_decide(0).await?.is_empty(), "with a notice: {told}. The money went out of the payout again, and nobody is shown whose it was");
    ensure!(w.book().await?.charges.len() == 1, "with a notice: {told}. It was charged again before anybody decided");
    w.proven().await
}

/// Harbor had it as given back. It is not, so the payer has it as credit or it can be given once more.
async fn the_refund_is_back(told: bool, event: impl FnOnce(String) -> Event) -> Result<()> {
    let (mut w, refund) = refund_paid_out().await?;
    w.bank(event(refund)).await?;
    next_payout(&mut w).await?;
    ensure!(w.last_refund_is(0).await? == "failed", "with a notice: {told}. The payer never got the refund, and Harbor says {}", w.last_refund_is(0).await?);
    w.proven().await
}

#[tokio::test]
async fn a_payment_whose_money_never_came_is_shown_with_a_notice() -> Result<()> {
    the_money_is_gone_again(true, |payment| Event::NotReceived { payment, told: true }).await
}

#[tokio::test]
async fn a_payment_whose_money_never_came_is_shown_by_the_report_alone() -> Result<()> {
    the_money_is_gone_again(false, |payment| Event::NotReceived { payment, told: false }).await
}

#[tokio::test]
async fn a_payment_that_fails_after_its_payout_is_shown() -> Result<()> {
    the_money_is_gone_again(true, |payment| Event::CaptureFailed { payment }).await
}

#[tokio::test]
async fn a_refund_that_fails_after_its_payout_is_not_given() -> Result<()> {
    the_refund_is_back(true, |refund| Event::RefundFails { refund }).await
}

#[tokio::test]
async fn a_refund_nobody_processed_is_not_given_with_a_notice() -> Result<()> {
    the_refund_is_back(true, |refund| Event::RefundNotCleared { refund, told: true }).await
}

#[tokio::test]
async fn a_refund_nobody_processed_is_not_given_by_the_report_alone() -> Result<()> {
    the_refund_is_back(false, |refund| Event::RefundNotCleared { refund, told: false }).await
}
