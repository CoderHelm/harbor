//! Lines of a settlement report that take money back or give it back after a payout. Two of them have a notice that is
//! off until a club asks for it, so the report may be the only word of them.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::world::{Member, PRICE, World, causes};
use serde_json::Value;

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

/// What Harbor logs every night while a notice it could not act on waits for a person.
const UNREAD: &str = "news about a payment that could not be read";

/// The club has the amount again for now, and the payer has the refund. So it is neither credit nor given once more, also
/// when the refund is processed after all and booked a second time.
async fn the_payer_has_it(told: bool) -> Result<()> {
    let (mut w, refund) = refund_paid_out().await?;
    let owed = w.owes(0).await?;
    if told {
        // Nobody looks at it here: four nights after each of the two events, and one after the servers were started again.
        causes(UNREAD, 9)?;
        w.grumbles = &[UNREAD];
    }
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

/// It comes, and the report is the only word of it again. Every line has its place then.
async fn it_comes_late(w: &mut World, payment: String) -> Result<()> {
    w.bank(Event::ReceivedLate { payment }).await?;
    next_payout(w).await?;
    let open: Vec<String> = w.books().await?.paid_out.into_iter().filter(|l| l.problem.is_some()).map(|l| format!("{l:?}")).collect();
    ensure!(open.is_empty(), "the money came and went and came, and lines are left over: {open:?}");
    Ok(())
}

/// Harbor's account of the payer: what is owed, and what is credit.
async fn stands_at(w: &World, owes: i64, credit: i64) -> Result<()> {
    let account = w.get(&format!("/v1/billing/accounts/{}", w.account(0))).await?;
    ensure!(account["owes_minor"] == owes && account["credit_minor"] == credit, "{owes} should be owed and {credit} be credit, and it is {account}");
    Ok(())
}

#[tokio::test]
async fn money_that_comes_late_is_not_taken_twice() -> Result<()> {
    let (mut w, payment) = nothing_came().await?;
    stands_at(&w, 0, 0).await?;
    // Nobody has said yet that it will not come, so a press for it would only take it twice.
    ensure!(!w.charge(0, PRICE, None).await?.went()?, "one press charged it again, and nobody had to decide about the missing payment");
    it_comes_late(&mut w, payment).await?;
    ensure!(w.book().await?.charges.len() == 1, "the money came late, and it was charged again");
    ensure!(w.to_decide(0).await?.is_empty(), "the money came, and it still stands as missing");
    stands_at(&w, 0, 0).await?;
    w.proven().await
}

/// Another month falls due while the money is missing. The payer is held, so nothing is charged for it either.
#[tokio::test]
async fn nothing_else_is_charged_while_money_is_missing() -> Result<()> {
    let (mut w, payment) = nothing_came().await?;
    w.days(31).await?;
    w.bill().await?;
    w.days(8).await?;
    ensure!(w.book().await?.charges.len() == 1, "the next month was charged while the money of the first is missing");
    ensure!(!w.to_decide(0).await?.is_empty(), "nobody is shown it any more");
    it_comes_late(&mut w, payment).await?;
    w.proven().await
}

/// The first report was missed and is read after the one that takes the money back. Its line is not the money coming late.
#[tokio::test]
async fn an_old_line_read_late_is_not_the_money() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.days(1).await?;
    w.bank(Event::Payout).await?;
    w.bank(Event::NoticesWait(true)).await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::NotReceived { payment: payment.clone(), told: false }).await?;
    w.days(1).await?;
    w.payout().await?;
    ensure!(w.books().await?.paid_out.len() == 1, "Harbor has read the first report already, so this story shows nothing");
    w.bank(Event::NoticesWait(false)).await?;
    w.deliver().await?;
    w.days(3).await?;
    ensure!(!w.to_decide(0).await?.is_empty(), "the money did not come, and nobody is shown it");
    ensure!(w.book().await?.charges.len() == 1, "it was charged again before anybody decided");
    w.holds().await?;
    it_comes_late(&mut w, payment).await?;
    ensure!(w.to_decide(0).await?.is_empty(), "the money came, and it still stands as missing");
    stands_at(&w, 0, 0).await?;
    w.proven().await
}

/// Somebody says that it will not come. It is owed again, and still nothing is charged by itself.
async fn given_up(w: &mut World) -> Result<String> {
    let first = w.payment(0).await?["id"].as_str().unwrap_or_default().to_string();
    w.days(12).await?;
    ensure!(w.was_not_collected(&first).await?, "nobody can say that it was not collected");
    w.days(8).await?;
    ensure!(w.book().await?.charges.len() == 1, "it was charged again, and nobody pressed for it");
    stands_at(w, PRICE, 0).await?;
    Ok(first)
}

/// The payer has paid another way, and the money comes. It counts once on its own payment, and what is too much is
/// credit. Somebody is shown both payments, and nothing is given back by itself.
async fn both_were_paid(mut w: World, late: String, first: &str) -> Result<()> {
    let charges = w.book().await?.charges.len();
    it_comes_late(&mut w, late).await?;
    let book = w.book().await?;
    ensure!((book.charges.len(), book.refunds.len()) == (charges, 0), "after it came, Harbor charged or gave back by itself");
    stands_at(&w, 0, PRICE).await?;
    let payments = w.payments(0).await?;
    let other = payments.iter().find(|p| p["id"] != first).context("there is no other payment")?;
    let names = |on: &Value, one: &Value| {
        let look = on["look"].as_str().unwrap_or_default();
        [&one["id"], &one["provider_ref"]].iter().any(|r| r.as_str().is_some_and(|r| look.contains(r)))
    };
    let late = payments.iter().find(|p| p["id"] == first).context("the first payment is gone")?;
    ensure!(names(late, other) || names(other, late), "nobody is shown that both were paid: {payments:?}");
    w.proven().await
}

#[tokio::test]
async fn money_that_comes_late_after_another_charge_is_credit() -> Result<()> {
    let (mut w, late) = nothing_came().await?;
    let first = given_up(&mut w).await?;
    ensure!(w.charge(0, PRICE, None).await?.went()?, "a person may charge again, and Harbor said no");
    w.deliver().await?;
    w.paid_late(0, PRICE);
    both_were_paid(w, late, &first).await
}

/// Every notice comes twice here, so each report is read twice as well.
#[tokio::test]
async fn money_that_comes_late_after_cash_is_credit() -> Result<()> {
    let (mut w, late) = nothing_came().await?;
    w.notices_come(2);
    let first = given_up(&mut w).await?;
    ensure!(w.cash(0, PRICE).await?, "the desk could not take cash for it");
    w.paid_late(0, PRICE);
    both_were_paid(w, late, &first).await
}

/// A refund has left and nobody heard whether it goes through, and the bank takes the same debit back. Only the provider
/// knows how the refund ends. Until it says so, Harbor calls it neither done nor failed, and names the payment to a person.
async fn only_the_provider_ends_it(goes_out: bool) -> Result<()> {
    let mut w = World::open(vec![Member::debit()]).await?;
    w.bill().await?;
    let debit = w.last_taken(0).await?;
    w.bank(Event::Settle { payment: debit.clone() }).await?;
    w.days(2).await?;
    let path = format!("/v1/payments/{}", w.payment(0).await?["id"].as_str().unwrap_or_default());
    w.bank(Event::RefundsUnchecked).await?;
    w.bank(Event::RefundsLost { many: 100, done: true }).await?;
    ensure!(w.refund(0, path.trim_start_matches("/v1/payments/"), false).await?, "the refund was not asked for, so this story shows nothing");
    if !goes_out {
        w.bank(Event::RefundFails { refund: w.last_refund().await?, told: true }).await?;
    }
    w.bank(Event::NoticesWait(true)).await?;
    w.bank(Event::Chargeback { payment: debit, reason: "R10 Customer advises not authorized".into() }).await?;
    w.bar(0, "the bank returned a debit as unauthorized")?;
    for day in 0..3 {
        w.days(1).await?;
        let now = w.get(&path).await?;
        let refunds = now["refunds"].as_array().context("a payment has no refunds")?;
        ensure!(refunds.len() == 1, "{day} days later there is one refund, and Harbor shows {now}");
        ensure!(
            ["sent", "unknown"].contains(&refunds[0]["state"].as_str().unwrap_or_default()),
            "the provider has not said how the refund ended, and Harbor says {now}"
        );
        let page = w.get("/v1/payments?state=look&limit=200").await?;
        ensure!(
            page["payments"].as_array().is_some_and(|all| all.iter().any(|p| p["id"] == now["id"])),
            "the payer may have the money twice, and no list says so: {page}"
        );
    }
    w.bank(Event::NoticesWait(false)).await?;
    w.bank(Event::RefundsLost { many: 0, done: true }).await?;
    w.deliver().await?;
    w.days(3).await?;
    let now = w.get(&path).await?;
    let ends = if goes_out { "done" } else { "failed" };
    ensure!(now["refunds"].as_array().is_some_and(|all| all.len() == 1 && all[0]["state"] == ends), "the refund is {ends}, and Harbor says {now}");
    ensure!(w.book().await?.refunds.len() == 1, "the refund was asked for again");
    if !goes_out {
        return w.proven().await;
    }
    // The payer has it twice, which no rule allows and nobody could stop, so somebody has to be told.
    ensure!(now["look"].as_str().is_some_and(|l| l.contains("twice")), "the payer has the money twice, and nothing says so: {now}");
    Ok(())
}

#[tokio::test]
async fn a_refund_on_its_way_stays_open_after_the_bank_took_the_debit_back_and_goes_out() -> Result<()> {
    only_the_provider_ends_it(true).await
}

#[tokio::test]
async fn a_refund_on_its_way_stays_open_after_the_bank_took_the_debit_back_and_fails() -> Result<()> {
    only_the_provider_ends_it(false).await
}
