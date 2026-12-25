//! Stories of a club and its members. Each ends with the three books held against each other.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Event, Next};
use harbor_proof::relay::{Cut, places};
use harbor_proof::stopped::Saving;
use harbor_proof::world::{Member, PRICE, World, causes_between};
use serde_json::json;

fn members(n: usize) -> Vec<Member> {
    vec![Member::card(); n]
}

fn empty_card() -> Vec<Next> {
    vec![Next::Refuse("12".into())]
}

/// The money is taken, and Harbor hears nothing however often it asks at first.
fn silence() -> Vec<Next> {
    vec![Next::LoseAnswer; 3]
}

fn id(v: &serde_json::Value) -> String {
    v["id"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn a_month_is_billed_and_paid_once() -> Result<()> {
    let mut w = World::open(vec![Member::card(), Member::card(), Member::debit()]).await?;
    w.next(1, empty_card()).await?;
    w.bill().await?;
    w.bank(Event::Settle { payment: w.last_taken(2).await? }).await?;
    w.deliver().await?;
    w.days(8).await?;
    let book = w.book().await?;
    assert_eq!(book.charges.len(), 4, "one each, and a second one after the empty card");
    w.proven().await
}

/// Harbor stays up, and only the connection of whoever works on the run is gone.
#[tokio::test]
async fn a_run_that_loses_its_connection_is_taken_up_again() -> Result<()> {
    // Who of those that save at the same time had the lost connection is not always the same.
    causes_between("terminating connection due to administrator command", 7, 9)?;
    for saving in [Saving::Bill, Saving::Charge, Saving::Paid] {
        let mut w = World::open(members(3)).await?;
        let run = w.preview().await?;
        let held = w.hold(saving).await?;
        w.act(&run, json!({ "action": "start" })).await?;
        let waiting = w.who_waits(saving).await?;
        w.hang_up(&waiting).await?;
        held.let_go().await?;
        w.is_taken_up_again(&run).await.with_context(|| format!("the connection was lost while Harbor saved this: {saving:?}"))?;
        w.finished(&run).await?;
        assert_eq!(w.times_taken().await?, 3, "each month once");
        w.days(8).await?;
        assert_eq!(w.times_taken().await?, 3, "each month once, also later");
        w.proven().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_card_is_left_alone_after_a_lost_dispute() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.bill().await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::Chargeback { payment: payment.clone(), reason: "10.4 Other fraud".into() }).await?;
    w.bar(0, "the member disputed a charge on it")?;
    w.deliver().await?;
    w.bank(Event::DisputeLost { payment }).await?;
    w.deliver().await?;
    w.days(8).await?;
    w.proven().await
}

#[tokio::test]
async fn a_bank_account_is_left_alone_after_a_debit_nobody_agreed_to() -> Result<()> {
    let mut w = World::open(vec![Member::debit()]).await?;
    w.bill().await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::Settle { payment: payment.clone() }).await?;
    w.days(2).await?;
    w.bank(Event::Chargeback { payment, reason: "R10 Customer advises not authorized".into() }).await?;
    w.bar(0, "the bank returned a debit as unauthorized")?;
    w.deliver().await?;
    w.days(8).await?;
    w.proven().await
}

#[tokio::test]
async fn a_credited_bill_is_not_refunded_on_top() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.bill().await?;
    let payment = id(&w.payment(0).await?);
    let bill = w.bill_of(&payment).await?;
    w.credit_note(0, &bill).await?;
    w.refund(0, &payment, false).await?;
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn a_refund_that_came_back_is_given_once() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.bill().await?;
    let payment = id(&w.payment(0).await?);
    assert!(w.refund(0, &payment, false).await?);
    w.deliver().await?;
    w.days(3).await?;
    w.bank(Event::RefundReturned { refund: w.last_refund().await? }).await?;
    w.deliver().await?;
    w.refund(0, &payment, false).await?;
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn a_refused_question_is_not_a_refused_charge() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.next(0, silence()).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    let payment = id(&w.payment(0).await?);
    w.bank(Event::KeysRefused(true)).await?;
    w.ask_again(&payment).await?;
    w.bank(Event::KeysRefused(false)).await?;
    w.nights_without_word(8).await?;
    w.proven().await
}

#[tokio::test]
async fn cash_is_not_taken_while_a_charge_has_no_answer() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.next(0, silence()).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    w.cash(0, PRICE).await?;
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn a_card_is_not_tried_again_once_they_pay_by_invoice() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.next(0, empty_card()).await?;
    w.bill().await?;
    w.pays_by_invoice(0).await?;
    w.days(8).await?;
    w.proven().await
}

#[tokio::test]
async fn credit_is_used_before_a_card_is_charged() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.bill().await?;
    let payment = id(&w.payment(0).await?);
    assert!(w.refund(0, &payment, true).await?);
    w.deliver().await?;
    w.bank(Event::RefundReturned { refund: w.last_refund().await? }).await?;
    w.deliver().await?;
    w.days(8).await?;
    w.proven().await
}

#[tokio::test]
async fn money_that_never_came_after_all_is_owed_again() -> Result<()> {
    let (mut w, payment) = not_collected().await?;
    ensure!(!w.was_not_collected(&payment).await?, "it is owed again while the provider still tries");
    w.days(8).await?;
    ensure!(w.book().await?.charges.len() == 1, "it was charged again before anybody decided");
    // Nothing more comes by itself now, so the list has to say what to do. This is red until
    // Harbor changes its sentence when the ten days are over.
    ensure!(!w.to_decide(0).await?.is_empty(), "nobody is shown it any more after ten days");
    let look = w.payment(0).await?["look"].as_str().unwrap_or_default().to_lowercase();
    ensure!(look.contains("ask the provider"), "after ten days without word it still says: {look}");
    w.holds().await?;
    pays_once_more(&w, &payment).await?;
    w.days(5).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.proven().await
}

/// The provider could not collect a payment that Harbor has as paid. It is on a list the same day,
/// and nothing else is charged for it while the provider may still get it.
async fn not_collected() -> Result<(World, String)> {
    let mut w = World::open(members(1)).await?;
    w.bill().await?;
    let payment = id(&w.payment(0).await?);
    w.bank(Event::CaptureFailed { payment: w.last_taken(0).await? }).await?;
    w.notices_come(2);
    w.deliver().await?;
    ensure!(!w.to_decide(0).await?.is_empty(), "nobody is shown that it was not collected");
    w.holds().await?;
    w.days(3).await?;
    ensure!(w.book().await?.charges.len() == 1, "it was charged again while the provider still tries");
    Ok((w, payment))
}

/// Somebody decides that it will not come, and charges the member again.
async fn pays_once_more(w: &World, payment: &str) -> Result<()> {
    ensure!(w.was_not_collected(payment).await?, "nobody can say that it was not collected");
    w.holds().await?;
    w.charge(0, PRICE, None).await?.went()?;
    w.deliver().await?;
    w.holds().await
}

/// The provider gets the money at its second try, a few days later.
#[tokio::test]
async fn money_that_came_at_the_second_try_counts_once() -> Result<()> {
    let (mut w, _) = not_collected().await?;
    w.bank(Event::CapturedAfterAll { payment: w.last_asked_for(0).await? }).await?;
    w.deliver().await?;
    w.days(12).await?;
    ensure!(w.book().await?.charges.len() == 1, "it was charged again although it came");
    w.proven().await
}

/// It comes when everybody had given up on it and the member had paid again. Harbor cannot prevent
/// that, so somebody is shown it the same day, and it counts once however often it is said.
#[tokio::test]
async fn money_that_came_after_everybody_gave_up_is_shown() -> Result<()> {
    let (mut w, payment) = not_collected().await?;
    let late = w.last_asked_for(0).await?;
    w.days(8).await?;
    pays_once_more(&w, &payment).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.bank(Event::CapturedAfterAll { payment: late }).await?;
    w.paid_late(0, PRICE);
    w.deliver().await?;
    w.holds().await?;
    w.days(3).await?;
    ensure!(w.book().await?.charges.len() == 2, "something was charged after it came");
    w.proven().await
}

/// Two members share a bill, so the run asks for one after the other. While the first charge has
/// no answer, somebody finds that both are the same person.
#[tokio::test]
async fn two_records_become_one_in_the_middle_of_a_run() -> Result<()> {
    let mut w = World::open(members(2)).await?;
    w.split(0, 1, 2_900).await?;
    let (first, second) = w.order_in_a_run();
    w.next(first, silence()).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.between(&run, second).await?;
    // Harbor may also say no for as long as the run goes on.
    eprintln!("in the middle of a run the two records became one: {}", w.merge(first, second).await?);
    w.finished(&run).await?;
    w.days(5).await?;
    w.proven().await
}

#[tokio::test]
async fn a_card_the_preview_did_not_show_is_not_charged() -> Result<()> {
    let mut w = World::open(vec![Member::with_a_spare_card(); 2]).await?;
    w.split(0, 1, 2_900).await?;
    let (first, second) = w.order_in_a_run();
    w.remove_card(second).await?;
    w.next(first, silence()).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.between(&run, second).await?;
    w.use_spare_card(second).await?;
    w.finished(&run).await?;
    w.proven().await
}

/// The preview is what somebody approves. A card chosen after it was made waits for the next month,
/// whether the preview showed no card or one that is gone.
#[tokio::test]
async fn a_card_chosen_after_the_preview_is_not_charged() -> Result<()> {
    for shown in [false, true] {
        let mut w = World::open(vec![Member::with_a_spare_card()]).await?;
        if !shown {
            w.remove_card(0).await?;
        }
        let run = w.preview().await?;
        if shown {
            w.remove_card(0).await?;
        }
        assert!(w.use_spare_card(0).await?, "the other card could not be chosen");
        w.act(&run, json!({ "action": "start" })).await?;
        w.finished(&run).await?;
        ensure!(w.book().await?.charges.is_empty(), "a card that the preview did not show was charged");
        w.holds().await.with_context(|| format!("the preview showed a card: {shown}"))?;
        // The next preview shows it, so the month is paid with it.
        w.bill().await?;
        ensure!(w.times_taken().await? == 1, "the month was not paid once after the second preview");
        w.proven().await.with_context(|| format!("the preview showed a card: {shown}"))?;
    }
    Ok(())
}

/// The bank gives a reason that nobody knows. A person has to look first, and until then nothing
/// tries the card again.
#[tokio::test]
async fn a_reason_nobody_knows_waits_for_a_person() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.next(0, vec![Next::Refuse("99".into())]).await?;
    w.bill().await?;
    let decide = w.to_decide(0).await?;
    ensure!(decide.len() == 1 && decide[0]["cause"] == "unknown", "nobody is shown it: {decide:?}");
    ensure!(!decide[0]["to_say"].as_str().unwrap_or_default().is_empty(), "nothing says what to do: {}", decide[0]);
    w.holds().await?;
    w.days(12).await?;
    ensure!(w.book().await?.charges.len() == 1, "the card was tried again by itself");
    ensure!(w.charge(0, PRICE, None).await?.went()?, "a person cannot charge it either");
    w.days(3).await?;
    ensure!(w.times_taken().await? == 1, "it was not paid once");
    w.proven().await
}

/// Several people press the button for the same bill at the same moment.
#[tokio::test]
async fn one_bill_is_charged_once_whoever_presses() -> Result<()> {
    let mut w = World::open(members(6)).await?;
    for n in 0..6 {
        w.next(n, empty_card()).await?;
    }
    w.bill().await?;
    for n in 0..6 {
        let bill = w.bill_for(n).await?;
        let press = || w.charge(n, PRICE, Some(&bill));
        let (a, b, c, d) = tokio::join!(press(), press(), press(), press());
        assert!([a?, b?, c?, d?].into_iter().any(|r| r.went().unwrap_or(false)), "nobody could charge it");
    }
    w.deliver().await?;
    w.proven().await
}

/// Somebody still has the bill open on their screen as it was before a colleague charged it.
#[tokio::test]
async fn a_bill_that_was_just_paid_is_not_charged_again() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.next(0, empty_card()).await?;
    w.bill().await?;
    let bill = w.bill_for(0).await?;
    assert!(w.charge(0, PRICE, Some(&bill)).await?.went()?, "nobody could charge it");
    w.deliver().await?;
    w.charge(0, PRICE, Some(&bill)).await?.went()?;
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn a_request_without_a_key_does_not_charge_twice() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.next(0, empty_card()).await?;
    w.bill().await?;
    w.charge_twice_without_a_key(0, PRICE).await?;
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn a_gift_card_is_spent_or_refunded_and_not_both() -> Result<()> {
    let mut w = World::open(members(2)).await?;
    w.next(1, empty_card()).await?;
    w.bill().await?;
    let (code, bill) = w.sell_gift_card(0, PRICE).await?;
    let payment = id(&w.charge(0, PRICE, Some(&bill)).await?.done()?);
    w.deliver().await?;
    w.use_gift_card(1, 0, &code, PRICE).await?;
    w.refund_gift_card(0, &payment, PRICE).await?;
    w.deliver().await?;
    w.proven().await
}

/// The provider names the payment in every notice of a dispute only when the merchant switched
/// that on.
#[tokio::test]
async fn money_that_leaves_in_a_second_dispute_is_not_overlooked() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.bill().await?;
    let payment = w.last_taken(0).await?;
    w.bank(Event::Chargeback { payment: payment.clone(), reason: "13.1 Not provided".into() }).await?;
    w.deliver().await?;
    w.bank(Event::DisputeWon { payment: payment.clone() }).await?;
    w.deliver().await?;
    w.bank(Event::NameOriginals(false)).await?;
    w.bank(Event::SecondChargeback { payment }).await?;
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn a_run_goes_on_after_the_power_was_cut_anywhere() -> Result<()> {
    let mut w = World::open(members(2)).await?;
    let all = w.statements_to_bill().await?;
    w.proven().await?;
    let step = (all / places()).max(1);
    let (mut cut_off, mut tried) = (0, 0);
    for at in (1..=all).step_by(usize::try_from(step)?) {
        for cut in [Cut::Before(at), Cut::After(at)] {
            tried += 1;
            let mut w = World::open(members(2)).await?;
            let place = || format!("the power was cut {cut:?} of {all}");
            cut_off += u64::from(w.bill_through_a_power_cut(cut).await.with_context(place)?);
            w.proven().await.with_context(place)?;
        }
    }
    // Counting differs a little from one run to the next, so the last places can be missed.
    ensure!(cut_off * 10 >= tried * 8, "the power went only {cut_off} times of {tried}");
    Ok(())
}

/// Payments, a refund, a disputed charge and a second payout. The report is announced twice.
#[tokio::test]
async fn every_payout_is_matched_line_by_line() -> Result<()> {
    let mut w = World::open(members(3)).await?;
    w.notices_come(2);
    w.bill().await?;
    w.days(1).await?;
    w.payout().await?;
    let payment = id(&w.payment(0).await?);
    w.refund(0, &payment, false).await?;
    let disputed = w.last_taken(1).await?;
    w.bank(Event::Chargeback { payment: disputed.clone(), reason: "13.1 Not provided".into() }).await?;
    w.deliver().await?;
    w.bank(Event::DisputeWon { payment: disputed }).await?;
    w.days(1).await?;
    w.payout().await?;
    w.proven().await
}

/// Harbor knows that a debit is under way. It arrives, and the report of the payout it is in comes before that notice.
async fn a_debit_is_paid_out_before_its_word() -> Result<(World, String)> {
    let mut w = World::open(vec![Member::debit()]).await?;
    w.bill().await?;
    w.days(3).await?;
    let debit = w.last_taken(0).await?;
    w.bank(Event::Settle { payment: debit.clone() }).await?;
    w.bank(Event::NoticesWait(true)).await?;
    w.payout().await?;
    ensure!(w.payment(0).await?["state"] == "pending", "Harbor knows already that it arrived, so this story shows nothing");
    Ok((w, debit))
}

#[tokio::test]
async fn a_payout_can_be_reported_before_its_debit_has_arrived() -> Result<()> {
    let (mut w, _) = a_debit_is_paid_out_before_its_word().await?;
    w.bank(Event::NoticesWait(false)).await?;
    w.days(2).await?;
    ensure!(w.payment(0).await?["state"] == "paid", "the debit arrived, and Harbor does not know");
    w.proven().await
}

/// The bank takes it back before Harbor has heard that it arrived.
#[tokio::test]
async fn a_payout_can_be_reported_before_its_debit_bounces() -> Result<()> {
    let (mut w, debit) = a_debit_is_paid_out_before_its_word().await?;
    w.bank(Event::Chargeback { payment: debit, reason: "R10 Customer advises not authorized".into() }).await?;
    w.bar(0, "the bank returned a debit as unauthorized")?;
    w.bank(Event::NoticesWait(false)).await?;
    w.days(1).await?;
    w.payout().await?;
    w.days(8).await?;
    ensure!(w.owes(0).await? == PRICE, "the bank took the debit back, and Harbor says that {} is owed", w.owes(0).await?);
    w.proven().await
}

/// The provider could not collect it after all, and takes it out of the next payout.
#[tokio::test]
async fn a_payout_can_be_reported_before_its_debit_fails() -> Result<()> {
    let (mut w, debit) = a_debit_is_paid_out_before_its_word().await?;
    w.bank(Event::CaptureFailed { payment: debit }).await?;
    w.bank(Event::NoticesWait(false)).await?;
    w.days(1).await?;
    w.payout().await?;
    w.days(2).await?;
    w.proven().await
}

/// Harbor knows that the provider has the refund, and not yet that it went out.
#[tokio::test]
async fn a_payout_can_be_reported_before_its_refund_is_known() -> Result<()> {
    let mut w = World::open(members(1)).await?;
    w.bill().await?;
    w.days(1).await?;
    w.payout().await?;
    let payment = id(&w.payment(0).await?);
    ensure!(w.refund(0, &payment, false).await?, "the refund was not asked for");
    w.bank(Event::NoticesWait(true)).await?;
    w.payout().await?;
    ensure!(w.last_refund_is(0).await? == "sent", "Harbor knows already how it ended, so this story shows nothing");
    w.bank(Event::NoticesWait(false)).await?;
    w.days(2).await?;
    ensure!(w.last_refund_is(0).await? == "done", "the refund went out, and Harbor does not know");
    w.proven().await
}

/// A charge has no answer, and the report of the payout it is in comes before the notice about it.
#[tokio::test]
async fn a_payout_can_be_reported_before_its_payments_are_known() -> Result<()> {
    let mut w = World::open(members(2)).await?;
    w.next(0, silence()).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    w.bank(Event::Payout).await?;
    w.deliver_backwards().await?;
    w.proven().await
}
