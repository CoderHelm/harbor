//! Something else happens while Harbor does not know what became of its question.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::beside::Stop;
use harbor_proof::world::{Member, PRICE, World};
use serde_json::json;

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

/// Why a charge that has no answer yet may not be taken any more.
#[derive(Clone, Copy, Debug)]
enum Since {
    CardRemoved,
    /// Staff took the bill off.
    LessOwed,
    /// The bank takes back what was paid before.
    BankQuestioned,
}

/// The next request arrives and its answer is lost, or it does not arrive. So do as many more that ask for it.
fn silence(arrives: bool, more: usize) -> Vec<Next> {
    let first = if arrives { Next::LoseAnswer } else { Next::LoseRequest };
    [vec![first], vec![Next::LoseRequest; more]].concat()
}

/// Nobody knows whether a charge was taken, and then it may not be taken any more. Asking what became of it must not
/// take the money, and in the end it is paid once if the first request had arrived, and otherwise not at all.
async fn may_not_be_taken_since(mut w: World, since: Since, arrives: bool, reason: &str) -> Result<()> {
    let mut earlier = String::new();
    if matches!(since, Since::BankQuestioned) {
        w.bill().await?;
        earlier = w.last_taken(0).await?;
        w.until("2031-04-01", true).await?;
    }
    let before = taken(&w).await?;
    let paid = before + usize::from(arrives);
    w.next(0, silence(arrives, 2)).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    let asked = w.payments(0).await?.into_iter().find(|p| p["state"] == "sent" || p["state"] == "unknown");
    let payment = asked.context("Harbor knows how it ended, so this story shows nothing")?["id"].as_str().unwrap_or_default().to_string();
    ensure!(taken(&w).await? == paid, "the first request did not end as this story wants it");
    w.bank(Event::NoticesWait(true)).await?;
    match since {
        Since::CardRemoved => w.remove_card(0).await?,
        Since::LessOwed => {
            let bill = w.bill_for(0).await?;
            w.credit_note(0, &bill).await?;
            w.bar(0, "nothing is owed any more")?;
        }
        Since::BankQuestioned => {
            w.bank(Event::Chargeback { payment: earlier, reason: reason.into() }).await?;
            w.bar(0, "the bank took an earlier payment back")?;
            w.deliver().await?;
        }
    }
    regular_work_twice(&mut w).await?;
    ensure!(taken(&w).await? == paid, "it may not be taken any more, and asking what became of it took the money");
    w.nights_without_word(2).await?;
    ensure!(taken(&w).await? == paid, "it may not be taken any more, and asking again days later took the money");
    w.bank(Event::NoticesWait(false)).await?;
    w.live_on(2, true).await?;
    w.a_person_ends_the_others().await?;
    ensure!(!w.is_open(&payment).await?, "the charge still has no end");
    ensure!(taken(&w).await? == paid, "it may not be taken any more, and Harbor took it by itself");
    if matches!(since, Since::CardRemoved) {
        let owes = if arrives { 0 } else { PRICE };
        ensure!(w.owes(0).await? == owes, "{owes} is owed, and Harbor says {}", w.owes(0).await?);
    }
    w.proven().await
}

/// With the first request lost and with only its answer lost. What is wrong with one does not hide the other.
async fn at(stripe: bool, since: Since) -> Result<()> {
    let mut wrong = Vec::new();
    for arrives in [false, true] {
        let members = vec![Member::card()];
        let (w, reason) = if stripe { (World::open_with_stripe(members).await?, "fraudulent") } else { (World::open(members).await?, "10.4 Other fraud") };
        if let Err(e) = may_not_be_taken_since(w, since, arrives, reason).await {
            wrong.push(format!("the first request arrived: {arrives}. {e:#}"));
        }
    }
    ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[tokio::test]
async fn a_charge_without_an_answer_is_not_taken_from_a_removed_card() -> Result<()> {
    at(false, Since::CardRemoved).await
}

#[tokio::test]
async fn a_charge_without_an_answer_is_not_taken_from_a_removed_card_at_stripe() -> Result<()> {
    at(true, Since::CardRemoved).await
}

#[tokio::test]
async fn a_charge_without_an_answer_is_not_taken_once_nothing_is_owed() -> Result<()> {
    at(false, Since::LessOwed).await
}

#[tokio::test]
async fn a_charge_without_an_answer_is_not_taken_once_nothing_is_owed_at_stripe() -> Result<()> {
    at(true, Since::LessOwed).await
}

#[tokio::test]
async fn a_charge_without_an_answer_is_not_taken_after_the_bank_questioned_another() -> Result<()> {
    at(false, Since::BankQuestioned).await
}

#[tokio::test]
async fn a_charge_without_an_answer_is_not_taken_after_the_bank_questioned_another_at_stripe() -> Result<()> {
    at(true, Since::BankQuestioned).await
}

/// The club wants to go back to its old system while a charge has no answer. Harbor may make it wait. However that
/// ends, both systems together take the month once.
async fn the_club_goes_back(arrives: bool) -> Result<()> {
    let mut w = World::open_beside(vec![Member::card()]).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    let before = taken(&w).await?;
    w.next(0, silence(arrives, 5)).await?;
    let run = w.approved_preview().await?;
    ensure!(w.starts(&run).await?, "the run did not begin");
    w.go_on_without_word(&run).await?;
    ensure!(taken(&w).await? == before + usize::from(arrives), "the first request did not end as this story wants it");
    w.minutes(11)?;
    w.nightly().await?;
    let mut back = w.ask_to_give_back().await?;
    if back {
        w.they_went_back().await?;
        w.old_run().await?;
    }
    w.minutes(11)?;
    w.nightly().await?;
    w.days(3).await?;
    if !back {
        back = w.ask_to_give_back().await?;
        ensure!(back, "the charge has its answer, and the club still may not go back");
        w.they_went_back().await?;
    }
    w.old_run().await?;
    w.follow().await?;
    w.days(2).await?;
    let both = taken(&w).await? - before;
    ensure!(both == 1, "the two systems together took one month {both} times");
    w.proven().await
}

#[tokio::test]
async fn a_month_is_paid_once_when_the_club_goes_back_before_a_lost_request_is_asked_again() -> Result<()> {
    the_club_goes_back(false).await
}

#[tokio::test]
async fn a_month_is_paid_once_when_the_club_goes_back_before_a_lost_answer_is_known() -> Result<()> {
    the_club_goes_back(true).await
}
