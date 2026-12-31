//! Something else happens while Harbor does not know what became of its question.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Event, OfDebits, State};
use harbor_proof::beside::Stop;
use harbor_proof::world::{Member, NO_WORD, PRICE, World, causes};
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
    // Harbor has asked three times by now and heard nothing.
    let given = refunds(&w).await?;
    ensure!((given > 0) == done, "the first request did not end as this story wants it");
    ensure!(given <= 1, "nobody had heard of the refund, and asking again gave it back {given} times");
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
    let twice =
        |p: &serde_json::Value| p["id"] == payment.as_str() && p["look"].as_str().is_some_and(|why| why.contains("refunded and also taken back by the bank"));
    let listed = page["payments"].as_array().is_some_and(|all| all.iter().any(twice));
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
    w.goes_silent(0, arrives).await?;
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
    // From here on whatever Harbor asks for would be done.
    w.speaks(0).await?;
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

/// When Stripe speaks again, and what is done about a charge that never arrived.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Speaks {
    SameDay,
    /// A step about the debt charges days later.
    DayLater,
    /// Somebody at the desk charges at once.
    DayLaterAndStaffCharge,
}

/// Harbor hears nothing from Stripe about a deleted card, so there only staff can take one away. They may once the charge
/// has its answer, and then nothing more is taken from it.
///
/// Within the day Harbor asks again under the same key, so a request that was lost is made up for that day. When Stripe was
/// silent for a day, Harbor only looks in its list. A charge that is not there was never taken. The bill is still owed then,
/// and is paid once by the next charge.
async fn removed_after_the_answer(mut w: World, arrives: bool, speaks: Speaks) -> Result<()> {
    w.goes_silent(0, arrives).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    let payment = w.payment(0).await?["id"].as_str().unwrap_or_default().to_string();
    if speaks != Speaks::SameDay {
        w.minutes(24 * 60)?;
    }
    regular_work_twice(&mut w).await?;
    ensure!(w.is_open(&payment).await?, "Stripe said nothing, and Harbor knows how the charge ended");
    ensure!(w.payments(0).await?.len() == 1 && taken(&w).await? == usize::from(arrives), "something else was charged before Stripe said anything");
    w.staff_may_not_remove_card(0).await?;
    w.speaks(0).await?;
    regular_work_twice(&mut w).await?;
    w.deliver().await?;
    ensure!(!w.is_open(&payment).await?, "the charge still has no end");
    let now = w.payment(0).await?;
    if arrives || speaks == Speaks::SameDay {
        ensure!(now["state"] == "paid" && taken(&w).await? == 1, "one charge took the money {} times, and Harbor says {now}", taken(&w).await?);
    } else {
        ensure!(now["state"] == "missed" && taken(&w).await? == 0, "it never arrived, the money was taken {} times, and Harbor says {now}", taken(&w).await?);
        ensure!(now["decline_text"].as_str().is_some_and(|t| t.contains("nothing was taken")), "nobody is told that nothing was taken: {now}");
        ensure!(w.owes(0).await? == PRICE, "nothing was taken, and Harbor says that {} is owed", w.owes(0).await?);
        let failures = w.get(&format!("/v1/billing/failures?payment_id={payment}")).await?;
        let told = failures[0]["to_say"].as_str().unwrap_or_default();
        ensure!(told.contains("could not collect") && told.contains("try again"), "the payer is told: {failures}");
        if speaks == Speaks::DayLaterAndStaffCharge {
            let bill = w.bill_for(0).await?;
            w.charge(0, PRICE, Some(&bill)).await?.done()?;
            ensure!(taken(&w).await? == 1, "staff charged for the bill, and it was paid {} times", taken(&w).await?);
        }
        w.days(5).await?;
        ensure!(taken(&w).await? == 1 && w.payments(0).await?.len() == 2, "the card is still there, and the bill was paid {} times", taken(&w).await?);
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
        let (mut w, reason) = if stripe { (World::open_with_stripe(members).await?, "fraudulent") } else { (World::open(members).await?, "10.4 Other fraud") };
        // Harbor finds the charge in Stripe's list. Its notice comes on the evening of the third day, after the work of that day.
        if stripe && arrives && matches!(since, Since::LessOwed) {
            causes(NO_WORD, 1)?;
            w.grumbles = &[NO_WORD];
        }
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
    let ends =
        [(false, Speaks::SameDay), (true, Speaks::SameDay), (true, Speaks::DayLater), (false, Speaks::DayLater), (false, Speaks::DayLaterAndStaffCharge)];
    for (arrives, speaks) in ends {
        let w = World::open_with_stripe(vec![Member::card()]).await?;
        if let Err(e) = removed_after_the_answer(w, arrives, speaks).await {
            wrong.push(format!("the first request arrived: {arrives}, Stripe speaks: {speaks:?}. {e:#}"));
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
    w.goes_silent(0, arrives).await?;
    let run = w.approved_preview().await?;
    ensure!(w.starts(&run).await?, "the run did not begin");
    w.go_on_without_word(&run).await?;
    ensure!(w.times_taken_from(0).await? == before + usize::from(arrives), "the first request did not end as this story wants it");
    let asked = w.payments(0).await?.into_iter().find(|p| p["state"] == "sent" || p["state"] == "unknown");
    Ok(asked.context("Harbor knows how it ended, so this story shows nothing")?["id"].as_str().unwrap_or_default().to_string())
}

/// Harbor asks and hears nothing, and then the provider speaks. Until Harbor knows how the payment ended, nobody may be
/// given back.
async fn waits_for_the_answer(w: &mut World, payment: &str) -> Result<()> {
    w.may_not_go_back_for(0).await?;
    regular_work_twice(w).await?;
    ensure!(w.is_open(payment).await?, "the provider said nothing, and Harbor knows how the payment ended");
    w.may_not_go_back_for(0).await?;
    w.speaks(0).await?;
    for _ in 0..4 {
        regular_work_twice(w).await?;
        if !w.is_open(payment).await? {
            return w.deliver().await.map(drop);
        }
        w.may_not_go_back_for(0).await?;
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

/// Whether a payment without its money is owed again. For a card the list of a person is enough, since the provider can
/// still try again by itself. A bank debit is over.
async fn is_put_right(w: &World, payment: &str, debit: bool) -> Result<bool> {
    let page = w.get("/v1/payments?state=look&limit=200").await?;
    let listed = page["payments"].as_array().is_some_and(|all| all.iter().any(|p| p["id"] == payment));
    Ok(listed && !debit || w.owes(0).await? == PRICE)
}

/// The answer to a charge was lost. Then the provider says that it was taken and that the money is gone again, and both
/// notices arrive in the same moment. Whichever Harbor saves first, a person hears of it that same day.
async fn taken_and_gone(member: Member, first: &str, second: &str, dies: bool, disputed: bool) -> Result<()> {
    let debit = member.method != Member::card().method;
    let mut w = World::open(vec![member]).await?;
    w.bank(Event::DebitsSay(OfDebits::Taken)).await?;
    w.goes_silent(0, true).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    let asked = w.payments(0).await?.into_iter().find(|p| p["state"] == "sent" || p["state"] == "unknown");
    let payment = asked.context("Harbor knows how it ended, so this story shows nothing")?["id"].as_str().unwrap_or_default().to_string();
    let taken = w.last_taken(0).await?;
    let gone = if disputed { Event::Chargeback { payment: taken, reason: "10.4 Other fraud".into() } } else { Event::CaptureFailed { payment: taken } };
    w.bank(gone).await?;
    w.notices_cross(first, second, dies).await?;
    let seen = if debit {
        "the bank debit was not collected, and the 129.00 are not owed again"
    } else {
        "the provider has not got the 129.00, and Harbor says they were paid and lists them for nobody"
    };
    if !dies {
        // Nothing else has to come by for that.
        let mut right = false;
        for _ in 0..50 {
            right = is_put_right(&w, &payment, debit).await?;
            if right {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        ensure!(right, "both notices are through. {seen}");
    }
    w.speaks(0).await?;
    regular_work_twice(&mut w).await?;
    ensure!(is_put_right(&w, &payment, debit).await?, "the regular work came by. {seen}");
    w.proven().await
}

/// Harbor saves either of the two first. What is wrong with one order does not hide the other.
async fn in_one_moment(member: fn() -> Member, what: &str, dies: bool) -> Result<()> {
    let mut wrong = Vec::new();
    for (first, second) in [(what, "AUTHORISATION"), ("AUTHORISATION", what)] {
        if let Err(e) = taken_and_gone(member(), first, second, dies, what == "CHARGEBACK").await {
            wrong.push(format!("{first} is saved last. {e:#}"));
        }
    }
    ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[tokio::test]
async fn a_payment_that_is_not_collected_in_the_moment_it_is_taken_is_seen() -> Result<()> {
    in_one_moment(Member::card, "CAPTURE_FAILED", false).await
}

#[tokio::test]
async fn a_payment_that_is_disputed_in_the_moment_it_is_taken_is_seen() -> Result<()> {
    in_one_moment(Member::card, "CHARGEBACK", false).await
}

/// The power goes right after Harbor has saved the last of the two, and only the regular work comes by afterwards.
#[tokio::test]
async fn a_payment_not_collected_as_it_is_taken_is_seen_after_the_power_was_cut() -> Result<()> {
    in_one_moment(Member::card, "CAPTURE_FAILED", true).await
}

#[tokio::test]
async fn a_payment_disputed_as_it_is_taken_is_seen_after_the_power_was_cut() -> Result<()> {
    in_one_moment(Member::card, "CHARGEBACK", true).await
}

#[tokio::test]
async fn a_bank_debit_that_is_not_collected_in_the_moment_it_is_taken_is_owed() -> Result<()> {
    in_one_moment(Member::debit, "CAPTURE_FAILED", false).await
}

/// The provider pays out a payment in the moment in which Harbor hears that it was taken. The report is read while the
/// payment is not saved yet, so neither can see the other.
#[tokio::test]
async fn a_payment_paid_out_in_the_moment_it_is_taken_finds_its_place() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.goes_silent(0, true).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    w.bank(Event::Payout).await?;
    w.notices_cross("AUTHORISATION", "REPORT_AVAILABLE", false).await?;
    ensure!(w.payment(0).await?["state"] == "paid", "Harbor does not know that it was taken, so this story shows nothing");
    ensure!(w.books().await?.paid_out.len() == 1, "Harbor has not read the report, so this story shows nothing");
    let at_once = w.holds().await;
    w.nightly().await?;
    w.holds().await.context("the regular work came by")?;
    at_once.context("the regular work puts it right, and until then")?;
    w.speaks(0).await?;
    w.proven().await
}
