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
    /// Staff may not remove it then, but it can be deleted at the provider.
    CardGone,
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
        Since::CardGone => {
            w.staff_may_not_remove_card(0).await?;
            w.card_is_gone(0).await?;
            w.bar(0, "the card is gone")?;
        }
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
    if matches!(since, Since::CardGone) {
        let owes = if arrives { 0 } else { PRICE };
        ensure!(w.owes(0).await? == owes, "{owes} is owed, and Harbor says {}", w.owes(0).await?);
    }
    w.proven().await
}

/// Harbor hears nothing from Stripe about a deleted card, so there only staff can take one away. They may once the charge
/// has its answer, and then nothing more is taken from it.
///
/// Within the day Harbor asks again under the same key, so a request that was lost is made up for that day. When nobody asked
/// for a day, it only looks in Stripe's list. A charge that is not there was never taken, and a step about the debt makes a
/// new one days later.
async fn removed_after_the_answer(mut w: World, arrives: bool, same_day: bool) -> Result<()> {
    w.next(0, silence(arrives, if same_day { 2 } else { 0 })).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    let payment = w.payment(0).await?["id"].as_str().unwrap_or_default().to_string();
    ensure!(w.is_open(&payment).await?, "Harbor knows how it ended, so this story shows nothing");
    w.staff_may_not_remove_card(0).await?;
    if same_day {
        for _ in 0..6 {
            w.minutes(11)?;
            w.nightly().await?;
        }
    } else {
        w.days(1).await?;
    }
    ensure!(!w.is_open(&payment).await?, "the charge still has no end");
    let now = w.payment(0).await?["state"].as_str().unwrap_or_default().to_string();
    if arrives || same_day {
        ensure!(now == "paid" && taken(&w).await? == 1, "one charge took the money {} times, and Harbor says {now}", taken(&w).await?);
    } else {
        ensure!(now == "missed" && taken(&w).await? == 0, "it never arrived, the money was taken {} times, and Harbor says {now}", taken(&w).await?);
        ensure!(w.owes(0).await? == PRICE, "nothing was taken, and Harbor says that {} is owed", w.owes(0).await?);
        w.days(4).await?;
        ensure!(taken(&w).await? == 1, "the card is still there, and the bill was paid {} times", taken(&w).await?);
    }
    ensure!(w.owes(0).await? == 0, "it was paid, and Harbor says that {} is owed", w.owes(0).await?);
    w.remove_card(0).await?;
    w.days(8).await?;
    ensure!(taken(&w).await? == 1, "the card was removed, and charged again");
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
    at(false, Since::CardGone).await
}

#[tokio::test]
async fn a_card_stays_until_its_charge_has_an_answer_at_stripe() -> Result<()> {
    let mut wrong = Vec::new();
    for (arrives, same_day) in [(false, true), (true, true), (false, false), (true, false)] {
        let w = World::open_with_stripe(vec![Member::card()]).await?;
        if let Err(e) = removed_after_the_answer(w, arrives, same_day).await {
            wrong.push(format!("the first request arrived: {arrives}, Harbor asked again the same day: {same_day}. {e:#}"));
        }
    }
    ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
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

/// Bills April for whoever is with Harbor. The first request to the provider is lost, or its answer is, and so are some
/// that ask for it. Gives the payment that has no answer.
async fn april_has_no_answer(w: &mut World, arrives: bool) -> Result<String> {
    let before = w.times_taken_from(0).await?;
    w.next(0, silence(arrives, 2)).await?;
    let run = w.approved_preview().await?;
    ensure!(w.starts(&run).await?, "the run did not begin");
    w.go_on_without_word(&run).await?;
    ensure!(w.times_taken_from(0).await? == before + usize::from(arrives), "the first request did not end as this story wants it");
    let asked = w.payments(0).await?.into_iter().find(|p| p["state"] == "sent" || p["state"] == "unknown");
    Ok(asked.context("Harbor knows how it ended, so this story shows nothing")?["id"].as_str().unwrap_or_default().to_string())
}

/// Time goes by until Harbor knows how a payment ended. Until then nobody may be given back.
async fn waits_for_the_answer(w: &mut World, payment: &str) -> Result<()> {
    for _ in 0..4 {
        w.may_not_go_back_for(0).await?;
        w.minutes(11)?;
        w.nightly().await?;
        if !w.is_open(payment).await? {
            return w.deliver().await.map(drop);
        }
    }
    anyhow::bail!("the payment has no answer after four nights")
}

/// The payers want to go back to the old system while a charge has no answer. Harbor makes them wait and names the
/// payer. Then they go back, and both systems together took the month once.
async fn they_go_back(stripe: bool, who: Option<&[usize]>, arrives: bool) -> Result<()> {
    let members = vec![Member::card(); 2];
    let mut w = if stripe { World::open_beside_with_stripe(members).await? } else { World::open_beside(members).await? };
    if stripe {
        w.hand_over_by_name(who.context("at Stripe only a few move by name")?).await?;
    } else {
        w.hand_over(who, Stop::Really).await?;
    }
    w.until("2031-04-02", true).await?;
    let before = [w.times_taken_from(0).await?, w.times_taken_from(1).await?];
    w.old_run().await?;
    let payment = april_has_no_answer(&mut w, arrives).await?;
    waits_for_the_answer(&mut w, &payment).await?;
    w.give_back().await?;
    w.old_run().await?;
    w.follow().await?;
    w.days(2).await?;
    for (n, before) in before.into_iter().enumerate() {
        let both = w.times_taken_from(n).await? - before;
        ensure!(both == 1, "the two systems together took April from Ada{n} {both} times");
    }
    w.proven().await
}

/// With the first request lost and with only its answer lost.
async fn they_go_back_both_ways(stripe: bool, who: Option<&[usize]>) -> Result<()> {
    let mut wrong = Vec::new();
    for arrives in [false, true] {
        if let Err(e) = they_go_back(stripe, who, arrives).await {
            wrong.push(format!("the first request arrived: {arrives}. {e:#}"));
        }
    }
    ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[tokio::test]
async fn a_club_goes_back_only_when_every_charge_has_its_answer() -> Result<()> {
    they_go_back_both_ways(false, None).await
}

#[tokio::test]
async fn a_few_payers_go_back_only_when_every_charge_has_its_answer() -> Result<()> {
    they_go_back_both_ways(false, Some(&[0])).await
}

/// Harbor cannot look cards up at Stripe, so somebody takes on this payer by name.
#[tokio::test]
async fn a_few_payers_go_back_only_when_every_charge_has_its_answer_at_stripe() -> Result<()> {
    they_go_back_both_ways(true, Some(&[0])).await
}

/// One record belongs to somebody Harbor charges, the other to somebody the old system charges. Made one, one of the
/// two systems would lose sight of a charge without an answer.
#[tokio::test]
async fn a_payer_without_an_answer_is_not_made_one_with_somebody_the_old_system_charges() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    let before = [w.times_taken_from(0).await?, w.times_taken_from(1).await?];
    w.old_run().await?;
    let payment = april_has_no_answer(&mut w, true).await?;
    for (keep, gone) in [(0, 1), (1, 0)] {
        ensure!(!w.merge(keep, gone).await?, "the record of Ada{gone} went into the one of Ada{keep}, and each is charged by another system");
    }
    waits_for_the_answer(&mut w, &payment).await?;
    for (n, before) in before.into_iter().enumerate() {
        ensure!(w.times_taken_from(n).await? == before + 1, "April was not taken once from Ada{n}");
    }
    w.proven().await
}

/// Each came to Harbor in a group of their own, and one pays for the other from now on. The charge without an answer
/// stays with whoever it was asked of, and neither group goes back before it has one.
#[tokio::test]
async fn a_change_of_payer_does_not_hide_a_charge_without_an_answer() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 3]).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.hand_over(Some(&[1]), Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    let before = w.times_taken_from(0).await?;
    w.old_run().await?;
    let payment = april_has_no_answer(&mut w, true).await?;
    ensure!(!w.changes_payer(0, 2).await?, "somebody the old system charges pays for a member of Harbor's now");
    ensure!(w.changes_payer(0, 1).await?, "the payer could not be changed, so this story shows nothing");
    waits_for_the_answer(&mut w, &payment).await?;
    ensure!(w.times_taken_from(0).await? == before + 1, "April was not taken once");
    w.proven().await
}
