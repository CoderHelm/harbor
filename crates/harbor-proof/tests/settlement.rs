//! Lines of a settlement report that take money back or give it back after a payout. Two of them have a notice that is
//! off until a club asks for it, so the report may be the only word of them.

use anyhow::{Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::world::{Member, PRICE, World};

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
async fn the_refund_is_back(told: bool) -> Result<()> {
    let (mut w, refund) = refund_paid_out().await?;
    w.bank(Event::RefundFails { refund, told }).await?;
    next_payout(&mut w).await?;
    ensure!(w.last_refund_is(0).await? == "failed", "with a notice: {told}. The payer never got the refund, and Harbor says {}", w.last_refund_is(0).await?);
    w.proven().await
}

/// The club has the amount again for now, and the payer has the refund. So it is neither credit nor given once more, also
/// when the refund is processed after all and booked a second time.
async fn the_payer_has_it(told: bool) -> Result<()> {
    let (mut w, refund) = refund_paid_out().await?;
    let owed = w.owes(0).await?;
    for late in [Event::RefundNotCleared { refund: refund.clone(), told }, Event::RefundClearedLate { refund }] {
        let what = format!("with a notice: {told}, after {late:?}");
        w.bank(late).await?;
        next_payout(&mut w).await?;
        ensure!(w.last_refund_is(0).await? == "done", "{what}. The payer has the refund, and Harbor says {}", w.last_refund_is(0).await?);
        ensure!(w.owes(0).await? == owed, "{what}. The payer owed {owed}, and now {}", w.owes(0).await?);
        ensure!(w.book().await?.refunds.len() == 1, "{what}. It was given again");
    }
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
    the_refund_is_back(true).await
}

#[tokio::test]
async fn a_refund_that_fails_after_its_payout_is_not_given_by_the_report_alone() -> Result<()> {
    the_refund_is_back(false).await
}

#[tokio::test]
async fn a_refund_nobody_processed_stays_given_with_a_notice() -> Result<()> {
    the_payer_has_it(true).await
}

#[tokio::test]
async fn a_refund_nobody_processed_stays_given_by_the_report_alone() -> Result<()> {
    the_payer_has_it(false).await
}

/// The report takes the money of a payment back, and no notice tells of it.
async fn nothing_came() -> Result<(World, String)> {
    let mut w = paid_out().await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::NotReceived { payment: payment.clone(), told: false }).await?;
    next_payout(&mut w).await?;
    ensure!(!w.to_decide(0).await?.is_empty(), "nobody is shown whose money did not come");
    Ok((w, payment))
}

#[tokio::test]
async fn money_that_comes_late_is_not_taken_twice() -> Result<()> {
    let (mut w, payment) = nothing_came().await?;
    w.bank(Event::ReceivedLate { payment }).await?;
    next_payout(&mut w).await?;
    ensure!(w.book().await?.charges.len() == 1, "the money came late, and it was charged again");
    ensure!(w.owes(0).await? == 0, "the money came, and Harbor says that {} is owed", w.owes(0).await?);
    w.proven().await
}

/// A person charged again before it came. It counts once on its own payment, and what is too much is credit. Somebody is
/// shown both payments, and nothing is given back by itself.
#[tokio::test]
async fn money_that_comes_late_after_another_charge_is_credit() -> Result<()> {
    let (mut w, late) = nothing_came().await?;
    let first = w.payment(0).await?["id"].as_str().unwrap_or_default().to_string();
    w.days(12).await?;
    ensure!(w.book().await?.charges.len() == 1, "it was charged again before anybody decided");
    ensure!(w.was_not_collected(&first).await?, "nobody can say that it was not collected");
    w.charge(0, PRICE, None).await?.went()?;
    w.deliver().await?;
    let again = w.last_taken(0).await?;
    w.bank(Event::ReceivedLate { payment: late.clone() }).await?;
    w.paid_late(0, PRICE);
    next_payout(&mut w).await?;
    let book = w.book().await?;
    ensure!((book.charges.len(), book.refunds.len()) == (2, 0), "after it came, Harbor charged or gave back by itself");
    let account = w.get(&format!("/v1/billing/accounts/{}", w.account(0))).await?;
    ensure!(account["credit_minor"] == PRICE, "{PRICE} came in too much, and the credit is {}", account["credit_minor"]);
    let payments = w.payments(0).await?;
    let ids = |psp: &str| payments.iter().find(|p| p["provider_ref"] == psp).and_then(|p| p["id"].as_str()).unwrap_or("no such payment");
    let names = |on: &str, other: &str| {
        let look = payments.iter().find(|p| p["provider_ref"] == on).and_then(|p| p["look"].as_str()).unwrap_or_default();
        look.contains(other) || look.contains(ids(other))
    };
    ensure!(names(&late, &again) || names(&again, &late), "nobody is shown that {late} and {again} were both paid: {payments:?}");
    w.proven().await
}
