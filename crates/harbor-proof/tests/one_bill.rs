//! Stories of a payer who has more than one bill. What they owe altogether says nothing about the one
//! they pay now, so a second payment for it would take the money of the next.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::Next;
use harbor_proof::page::{Habits, OnPage};
use harbor_proof::stopped::Saving;
use harbor_proof::world::{Member, Reply, World, causes};
use serde_json::json;

const LOCKER: i64 = 5_000;
const LESSON: i64 = 7_000;
const OPEN: Habits = Habits { shows_begun: true, remembers_begun: true };

/// A member whose month is paid. Everything here is about what they buy besides.
async fn a_member() -> Result<World> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    ensure!(w.times_taken().await? == 1, "the month was not paid");
    Ok(w)
}

fn key() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// How many of them were done.
fn went(said: &[Reply]) -> Result<usize> {
    let mut done = 0;
    for one in said {
        done += usize::from(one.went()?);
    }
    Ok(done)
}

/// The locker was paid once. Whatever somebody presses for it now, nothing more is taken, and the other bill can still be paid.
async fn paid_and_never_again(mut w: World, locker: &str, lesson: Option<&str>) -> Result<()> {
    w.holds().await?;
    w.charge(0, LOCKER, Some(locker)).await?.went()?;
    w.deliver().await?;
    w.holds().await?;
    ensure!(w.times_taken().await? == 2, "the locker was not paid once");
    if let Some(lesson) = lesson {
        w.minutes(11)?;
        ensure!(w.charge(0, LESSON, Some(lesson)).await?.went()?, "the other bill cannot be paid");
    }
    w.deliver().await?;
    w.days(2).await?;
    w.proven().await
}

#[tokio::test]
async fn many_presses_at_once_pay_one_bill_once() -> Result<()> {
    for beside in [false, true] {
        let mut w = a_member().await?;
        let locker = w.rents_a_locker(0, LOCKER).await?;
        let lesson = if beside { Some(w.rents_a_locker(0, LESSON).await?) } else { None };
        // Every other one says yes to taking the same amount again, so only the bill itself can refuse it.
        let keys: Vec<String> = (0..if w.cloud().is_some() { 6 } else { 20 }).map(|_| key()).collect();
        let mut pressed = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            pressed.push(w.charge_also(0, LOCKER, key, json!({ "invoice_id": locker, "again": i % 2 == 1 })));
        }
        let said = together(pressed).await?;
        ensure!(went(&said)? > 0, "nobody could charge it");
        w.deliver().await?;
        paid_and_never_again(w, &locker, lesson.as_deref()).await.with_context(|| format!("with another bill open: {beside}"))?;
    }
    Ok(())
}

/// Does all of it at the same time.
async fn together<T>(does: Vec<impl Future<Output = Result<T>>>) -> Result<Vec<T>> {
    let mut left: Vec<_> = does.into_iter().map(Box::pin).collect();
    let mut said = Vec::new();
    std::future::poll_fn(|now| {
        left.retain_mut(|one| match one.as_mut().poll(now) {
            std::task::Poll::Pending => true,
            std::task::Poll::Ready(answer) => {
                said.push(answer);
                false
            }
        });
        if left.is_empty() { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await;
    said.into_iter().collect()
}

/// The payer has a page open for the locker, and buys something else before they pay on it.
#[tokio::test]
async fn a_page_and_the_desk_pay_one_bill_once() -> Result<()> {
    for beside in [false, true] {
        let mut w = a_member().await?;
        let locker = w.rents_a_locker(0, LOCKER).await?;
        let link = w.link_to_pay(0, "card", OPEN).await?;
        let page = w.page_behind(&link).await?;
        let lesson = if beside { Some(w.rents_a_locker(0, LESSON).await?) } else { None };
        let (paid, desk) = tokio::join!(w.on_page(&page, OnPage::Pays), w.charge(0, LOCKER, Some(&locker)));
        eprintln!("with another bill open: {beside}, paid on the page: {}, charged at the desk: {}", paid?, desk?.went()?);
        w.deliver().await?;
        w.half_hours(3).await?;
        paid_and_never_again(w, &locker, lesson.as_deref()).await.with_context(|| format!("with another bill open: {beside}"))?;
    }
    Ok(())
}

/// Somebody still has the paid bill on their screen, and the next one is open. No way to pay may take it.
#[tokio::test]
async fn a_paid_bill_takes_nothing_more_in_any_way() -> Result<()> {
    let mut w = a_member().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    let lesson = w.rents_a_locker(0, LESSON).await?;
    w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    w.deliver().await?;
    w.minutes(11)?;
    for how in ["cash", "check", "wire"] {
        let said = w.charge_also(0, LOCKER, &key(), json!({ "how": how, "reference": "1044", "invoice_id": locker })).await?;
        ensure!(!said.went()?, "a paid bill was paid again by {how}, and the money went to another");
    }
    paid_and_never_again(w, &locker, Some(&lesson)).await
}

/// Whoever is late reads the same words whether or not something else is owed, by the card and by hand.
#[tokio::test]
async fn whoever_presses_for_a_paid_bill_reads_that_it_is_paid() -> Result<()> {
    for beside in [false, true] {
        let mut w = a_member().await?;
        let locker = w.rents_a_locker(0, LOCKER).await?;
        let lesson = if beside { Some(w.rents_a_locker(0, LESSON).await?) } else { None };
        w.charge(0, LOCKER, Some(&locker)).await?.done()?;
        w.deliver().await?;
        for wait in [0, 11] {
            w.minutes(wait)?;
            for more in [json!({ "how": "stored" }), json!({ "how": "stored", "more_than_owed": true }), json!({ "how": "cash" })] {
                let mut press = more.clone();
                press["invoice_id"] = json!(locker);
                let said = w.charge_also(0, LOCKER, &key(), press).await?;
                let right = said.status == 409 && said.body.to_string().contains("This bill has been paid already. Nothing was taken.");
                ensure!(right, "{more} for a paid bill, with another open: {beside}, was answered {}: {}", said.status, said.body);
            }
        }
        paid_and_never_again(w, &locker, lesson.as_deref()).await?;
    }
    Ok(())
}

/// A charge was saved and its request got lost, so Harbor sends it again later. Until then the bill is
/// paid in cash, and something else is owed.
#[tokio::test]
async fn a_bill_paid_in_cash_before_its_charge_leaves_is_not_charged() -> Result<()> {
    let mut w = a_member().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    let lesson = w.rents_a_locker(0, LESSON).await?;
    // Harbor asks again seconds later by itself, so one lost request is not enough.
    w.charges_are_lost(0, true).await?;
    let charge = w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    let charge = charge["id"].as_str().context("the charge has no number")?.to_string();
    w.until_asked_to_the_end(&charge).await?;
    ensure!(w.times_taken().await? == 1 && w.is_open(&charge).await?, "the request was not lost, so this story shows nothing");
    w.charges_are_lost(0, false).await?;
    w.cash_all_the_same(0, LOCKER, &locker).await?;
    w.minutes(11)?;
    if let Err(why) = w.ask_again(&charge).await {
        // Harbor may have ended it already, and says so.
        ensure!(format!("{why:#}").contains("was answered 409"), "{why:#}");
    }
    w.deliver().await?;
    w.holds().await?;
    ensure!(w.times_taken().await? == 1, "the card was charged for a bill that was paid in cash");
    w.cash_all_the_same(0, LESSON, &lesson).await?;
    w.days(2).await?;
    ensure!(w.times_taken().await? == 1, "the card was charged after everything was paid in cash");
    w.proven().await
}

/// Harbor looked for the last time at what is owed, and its request has left. In that moment the bill is paid in cash.
/// Nobody can call the request back. So staff are asked first and are told that it may still go through. If it does, it is
/// taken once, a person is shown it, it pays nothing else meanwhile, and that person gives it back.
async fn cash_crosses_a_request_that_left(lost_before: usize) -> Result<()> {
    let mut w = a_member().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    w.rents_a_locker(0, LESSON).await?;
    w.next(0, vec![Next::LoseRequest; lost_before]).await?;
    w.charges_wait(0, true).await?;
    let charge = w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    let charge = charge["id"].as_str().context("the charge has no number")?.to_string();
    w.until_one_stands_at_the_door(0).await?;
    ensure!(w.times_taken().await? == 1 && w.is_open(&charge).await?, "the request did not wait, so this story shows nothing");
    let unasked = w.charge_also(0, LOCKER, &key(), json!({ "how": "cash", "invoice_id": locker })).await?;
    ensure!(unasked.status == 409, "a charge is on its way, and cash was taken without a question: {} {}", unasked.status, unasked.body);
    let said = w.cash_all_the_same(0, LOCKER, &locker).await?;
    ensure!(said["note"].as_str().is_some_and(|n| n.contains("may still go through")), "nobody is told that the card may still be charged: {said}");
    w.paid_late(0, LOCKER);
    w.charges_wait(0, false).await?;
    w.until_asked_to_the_end(&charge).await?;
    w.deliver().await?;
    let asked = w.requests_to_charge().await?;
    w.minutes(11)?;
    w.ask_again(&charge).await?;
    w.days(2).await?;
    ensure!(w.requests_to_charge().await? == asked, "Harbor asked for it again after the bill was paid in cash");
    ensure!(w.times_taken().await? == 2, "the request that had left was not taken once");
    let now = w.get(&format!("/v1/payments/{charge}")).await?;
    ensure!(now["state"] == "paid" && now["look"].is_string(), "nobody is asked to look at what was taken beside the cash: {now}");
    ensure!(!w.to_look_at(0).await?.is_empty(), "the payer is on no list");
    ensure!(w.owes(0).await? == LESSON, "the other bill was paid with what nobody has looked at yet");
    ensure!(w.refund(0, &charge, true).await?, "what was taken beside the cash cannot be given back");
    w.deliver().await?;
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (LESSON, 0), "it was given back, and they stand at {stands:?}");
    w.proven().await
}

#[tokio::test]
async fn cash_crosses_the_first_request_that_left() -> Result<()> {
    cash_crosses_a_request_that_left(0).await
}

/// The same with the last of the tries that Harbor makes by itself.
#[tokio::test]
async fn cash_crosses_the_last_request_that_left() -> Result<()> {
    cash_crosses_a_request_that_left(2).await
}

/// The provider took the money, and Harbor fails to write that down. Whoever pressed sees a payment without
/// an end, pressing again takes nothing, and later it is written down once.
#[tokio::test]
async fn an_answer_that_could_not_be_written_down_is_known_later() -> Result<()> {
    causes("this story refuses it", 1)?;
    let mut w = a_member().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    // On AWS the queue hands the answer over again right away, so there it fails once. A server would ask
    // the provider again seconds later, and is kept from it for as long as somebody looks.
    let by_queue = w.cloud().is_some();
    if by_queue {
        w.refuses_once(Saving::Paid, 0).await?;
    } else {
        w.refuses(Saving::Paid, 0).await?;
    }
    let (one, bill) = (key(), json!({ "invoice_id": locker }));
    let said = w.charge_also(0, LOCKER, &one, bill.clone()).await?;
    ensure!(w.times_taken().await? == 2, "the money was not taken, so this story shows nothing");
    ensure!(said.status < 300, "the money was taken, and staff were answered {}: {}", said.status, said.body);
    let charge = said.body["id"].as_str().context("the charge has no number")?.to_string();
    ensure!(by_queue || w.is_open(&charge).await?, "Harbor could not write down how it ended, and says that it did");
    ensure!(w.charge_also(0, LOCKER, &one, bill.clone()).await?.went()?, "the same request has another answer now");
    ensure!(!w.charge_also(0, LOCKER, &key(), bill).await?.went()?, "somebody could charge the bill again");
    ensure!(w.times_taken().await? == 2, "one bill was taken twice");
    w.refuses_nothing().await?;
    w.days(1).await?;
    ensure!(!w.is_open(&charge).await?, "a day later Harbor still does not know that it was paid");
    paid_and_never_again(w, &locker, None).await
}

/// Two people see that something is owed and both charge a part of it, without naming a bill. The second
/// did not mean it. What is owed altogether would allow both, so only the story can say that it was once.
async fn a_part_is_charged_once(says_what_it_saw: bool, at_once: bool) -> Result<()> {
    let mut w = a_member().await?;
    w.rents_a_locker(0, LOCKER).await?;
    let lesson = w.rents_a_locker(0, LESSON).await?;
    let saw = if says_what_it_saw { json!({ "owed_minor": LOCKER + LESSON }) } else { json!({}) };
    let (one, other) = (key(), key());
    if at_once {
        let (a, b) = tokio::join!(w.charge_also(0, LOCKER, &one, saw.clone()), w.charge_also(0, LOCKER, &other, saw));
        ensure!(went(&[a?, b?])? == 1, "two pressed at once, and it was not taken once");
    } else {
        w.charge_also(0, LOCKER, &one, saw.clone()).await?.done()?;
        let said = w.charge_also(0, LOCKER, &other, saw).await?;
        let right = if says_what_it_saw { said.status == 409 } else { said.status == 422 && said.body["field"] == "again" };
        ensure!(right, "the second was answered {}: {}", said.status, said.body);
    }
    w.deliver().await?;
    ensure!(w.times_taken().await? == 2, "a part of the debt was not charged once");
    w.minutes(11)?;
    ensure!(w.charge(0, LESSON, Some(&lesson)).await?.went()?, "the rest cannot be charged");
    w.deliver().await?;
    w.days(2).await?;
    w.proven().await
}

#[tokio::test]
async fn two_people_who_say_what_they_saw_charge_once() -> Result<()> {
    for at_once in [false, true] {
        a_part_is_charged_once(true, at_once).await.with_context(|| format!("at once: {at_once}"))?;
    }
    Ok(())
}

#[tokio::test]
async fn two_people_who_do_not_say_what_they_saw_charge_once() -> Result<()> {
    for at_once in [false, true] {
        a_part_is_charged_once(false, at_once).await.with_context(|| format!("at once: {at_once}"))?;
    }
    Ok(())
}

/// Somebody takes the same amount again on purpose, and the button is pressed twice. Enough is owed
/// for both, so only the key says that it is one request.
#[tokio::test]
async fn on_purpose_and_under_one_key_is_once() -> Result<()> {
    let mut w = a_member().await?;
    for _ in 0..3 {
        w.rents_a_locker(0, LOCKER).await?;
    }
    w.charge(0, LOCKER, None).await?.done()?;
    let one = key();
    let press = || w.charge_also(0, LOCKER, &one, json!({ "again": true }));
    let (a, b) = tokio::join!(press(), press());
    let said = [a?, b?];
    ensure!(went(&said)? > 0, "it was not taken on purpose either");
    ensure!(press().await?.went()?, "the same request has no answer afterwards");
    w.deliver().await?;
    ensure!(w.times_taken().await? == 3, "one request was not taken once");
    w.minutes(11)?;
    ensure!(w.charge(0, LOCKER, None).await?.went()?, "the last one cannot be charged");
    w.deliver().await?;
    w.days(2).await?;
    w.proven().await
}

/// The same under two keys, and only one of them is still owed. Saying `again` does not allow more than that.
#[tokio::test]
async fn on_purpose_under_two_keys_takes_no_more_than_is_owed() -> Result<()> {
    let mut w = a_member().await?;
    for _ in 0..2 {
        w.rents_a_locker(0, LOCKER).await?;
    }
    w.charge(0, LOCKER, None).await?.done()?;
    let (one, other) = (key(), key());
    let again = json!({ "again": true });
    let (a, b) = tokio::join!(w.charge_also(0, LOCKER, &one, again.clone()), w.charge_also(0, LOCKER, &other, again));
    ensure!(went(&[a?, b?])? == 1, "two took it on purpose at once, and it was owed once");
    w.deliver().await?;
    ensure!(w.times_taken().await? == 3, "it was not taken once more");
    w.days(2).await?;
    w.proven().await
}

/// Enough is owed for two more, and both people say what they saw. One of them is told that another
/// payment is on its way, or that less is owed by now, whichever comes first. Once the first is paid,
/// whoever still has the old amount on the screen is told both amounts.
#[tokio::test]
async fn on_purpose_from_two_screens_is_once_for_what_was_seen() -> Result<()> {
    let mut w = a_member().await?;
    for _ in 0..3 {
        w.rents_a_locker(0, LOCKER).await?;
    }
    w.charge(0, LOCKER, None).await?.done()?;
    let (one, other) = (key(), key());
    let saw = json!({ "again": true, "owed_minor": 2 * LOCKER });
    let (a, b) = tokio::join!(w.charge_also(0, LOCKER, &one, saw.clone()), w.charge_also(0, LOCKER, &other, saw.clone()));
    let said = [a?, b?];
    ensure!(went(&said)? == 1 && said.iter().any(|r| r.status == 409), "two pressed on purpose at once and heard {said:?}");
    w.deliver().await?;
    ensure!(w.times_taken().await? == 3, "it was not taken once more");
    let late = w.charge_also(0, LOCKER, &key(), saw).await?;
    let why = late.body["detail"].as_str().unwrap_or_default();
    ensure!(late.status == 409 && why.contains("50.00") && why.contains("100.00"), "an old screen was answered {}: {}", late.status, late.body);
    w.charge_also(0, LOCKER, &key(), json!({ "again": true, "owed_minor": LOCKER })).await?.done()?;
    w.deliver().await?;
    ensure!(w.times_taken().await? == 4, "the last one was not taken once");
    w.days(2).await?;
    w.proven().await
}

/// Two things of one price are no repeat, since each has a bill.
#[tokio::test]
async fn two_things_of_one_price_are_both_paid() -> Result<()> {
    let mut w = a_member().await?;
    let (one, other) = (w.rents_a_locker(0, LOCKER).await?, w.rents_a_locker(0, LOCKER).await?);
    for bill in [&one, &other] {
        ensure!(w.charge(0, LOCKER, Some(bill)).await?.went()?, "one of two things of the same price cannot be paid");
    }
    w.deliver().await?;
    ensure!(w.times_taken().await? == 3, "they were not paid once each");
    w.days(2).await?;
    w.proven().await
}

/// Two at the desk take the same part of one bill, a moment apart. The bill stays open, so nothing else stops the second.
/// Only who says that it is meant takes it again, and the same part of another bill needs no question. It waits for the
/// change that asks this for a named bill as well.
#[tokio::test]
async fn a_part_of_one_bill_is_not_taken_twice_unless_it_is_meant() -> Result<()> {
    const PART: i64 = 700;
    for first_in_cash in [false, true] {
        let mut w = a_member().await?;
        let locker = w.rents_a_locker(0, LOCKER).await?;
        let other = w.rents_a_locker(0, LOCKER).await?;
        if first_in_cash {
            w.cash_all_the_same(0, PART, &locker).await?;
        } else {
            w.charge(0, PART, Some(&locker)).await?.done()?;
        }
        w.deliver().await?;
        let by_card = w.times_taken().await?;
        for how in ["stored", "cash", "check", "wire"] {
            let said = w.charge_also(0, PART, &key(), json!({ "how": how, "reference": "1044", "invoice_id": locker })).await?;
            let right = said.status == 422 && said.body["field"] == "again";
            ensure!(right, "the same part a second time by {how}, the first in cash: {first_in_cash}, was answered {}: {}", said.status, said.body);
        }
        ensure!(w.times_taken().await? == by_card, "the card was charged although nobody said that it is meant");
        w.charge(0, PART, Some(&other)).await?.done()?;
        w.charge_also(0, PART, &key(), json!({ "again": true, "invoice_id": locker })).await?.done()?;
        w.deliver().await?;
        ensure!(w.times_taken().await? == by_card + 2, "the part of the other bill, and the one that was meant, were not taken once each");
        ensure!(w.owes(0).await? == 2 * LOCKER - 3 * PART, "three parts were paid, and Harbor says that {} is owed", w.owes(0).await?);
        w.proven().await?;
    }
    Ok(())
}
