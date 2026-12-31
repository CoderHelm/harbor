//! Stories of the card reader at the desk. A member whose card on file was refused comes in to pay.

use std::time::Duration;

use anyhow::{Result, ensure};
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::person::Press;
use harbor_proof::reader::AtReader;
use harbor_proof::world::{Member, PRICE, World, shopper};
use serde_json::json;

const DESK: &str = "V400m-100000001";
const DOOR: &str = "V400m-100000002";

fn pays() -> AtReader {
    AtReader::Pays { shopper: shopper(0) }
}

fn id(v: &serde_json::Value) -> String {
    v["id"].as_str().unwrap_or_default().to_string()
}

/// A member who owes a month, and a reader on the desk.
async fn somebody_owes() -> Result<(World, String)> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = w.add_reader(DESK).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    Ok((w, reader))
}

/// How much the provider has taken, in cents.
async fn taken(w: &World) -> Result<i64> {
    Ok(w.book().await?.charges.iter().filter(|c| c.state == State::Taken).map(|c| c.amount).sum())
}

#[tokio::test]
async fn a_debt_paid_at_the_reader_is_not_charged_again() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![pays()]).await?;
    let said = w.pay_at_reader(&reader, 0, PRICE).await?.done()?;
    assert_eq!(said["state"], "paid", "{said}");
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}

#[tokio::test]
async fn a_reader_that_says_no_leaves_the_debt() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![AtReader::Refused, AtReader::Stops, pays()]).await?;
    for _ in 0..2 {
        let said = w.pay_at_reader(&reader, 0, PRICE).await?.done()?;
        assert_eq!(said["state"], "declined", "{said}");
    }
    assert_eq!(taken(&w).await?, 0);
    w.pay_at_reader(&reader, 0, PRICE).await?.done()?;
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}

/// Staff see no answer and press again, then take cash. Nothing may be added to what was paid.
#[tokio::test]
async fn an_answer_lost_at_the_reader_is_not_paid_again() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![AtReader::PaysUnheard { shopper: shopper(0) }, pays()]).await?;
    w.pay_at_reader(&reader, 0, PRICE).await?.went()?;
    w.pay_at_reader(&reader, 0, PRICE).await?.went()?;
    w.cash(0, PRICE).await?;
    w.days(8).await?;
    w.proven().await
}

/// Harbor asks again for some seconds after the first request. It has given up by then, so that whatever it hears later comes
/// from asking anew.
async fn is_back(w: &World, payment: &str) -> Result<()> {
    w.until_asked_to_the_end(payment).await?;
    w.bank(Event::ReaderSilent { device: DESK.into(), silent: false }).await
}

/// Nobody presses for it and no notice comes. Harbor finds out by itself, minutes after the reader is back.
#[tokio::test]
async fn harbor_asks_a_reader_by_itself_what_became_of_a_payment() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![AtReader::PaysAndIsGone { shopper: shopper(0) }]).await?;
    let payment = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    is_back(&w, &payment).await?;
    ensure!(w.is_open(&payment).await?, "Harbor knows already how it ended, so this story shows nothing");
    w.minutes(6)?;
    w.regular_work().await?;
    for _ in 0..100 {
        if !w.is_open(&payment).await? {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let now = w.get(&format!("/v1/payments/{payment}")).await?;
    ensure!(now["state"] == "paid" && now["look"].is_null(), "Harbor did not ask the reader by itself: {now}");
    w.holds().await?;
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}

/// The reader took the money and was gone before it could say so. Minutes later it is back, and the
/// regular work and staff ask for it at the same moment.
/// All of them hear that it was paid, and it counts once.
#[tokio::test]
async fn an_answer_that_many_ask_for_at_once_counts_once() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.notices_come(2);
    w.at_reader(DESK, vec![AtReader::PaysAndIsGone { shopper: shopper(0) }]).await?;
    let payment = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    is_back(&w, &payment).await?;
    w.all_ask_at_once(DESK, &payment).await?;
    let now = w.get(&format!("/v1/payments/{payment}")).await?;
    assert!(now["state"] == "paid" && now["look"].is_null(), "the reader said that it was paid: {now}");
    w.holds().await?;
    w.deliver().await?;
    assert_eq!(w.told_others("payment.paid", &payment).await?, 1, "other programs hear once that it was paid");
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}

/// The same when the member left. It failed once, and the month is charged to their card once.
#[tokio::test]
async fn a_no_that_many_ask_for_at_once_counts_once() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    let payment = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    w.bank(Event::NobodyAtReader { device: DESK.into() }).await?;
    w.all_ask_at_once(DESK, &payment).await?;
    let now = w.get(&format!("/v1/payments/{payment}")).await?;
    assert_eq!(now["state"], "declined", "{now}");
    assert_eq!(w.told_others("payment.declined", &payment).await?, 1, "other programs hear once that it failed");
    assert_eq!(taken(&w).await?, 0);
    w.days(12).await?;
    w.rest().await?;
    assert_eq!(taken(&w).await?, PRICE, "the month is owed, once");
    w.proven().await
}

/// The same when the reader was reset. Nobody takes that for a no, and the notice settles it.
#[tokio::test]
async fn a_reader_that_forgot_and_is_asked_by_many_at_once_is_listed_once() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![AtReader::PaysAndIsGone { shopper: shopper(0) }, pays()]).await?;
    let payment = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    w.bank(Event::ReaderForgets { device: DESK.into() }).await?;
    is_back(&w, &payment).await?;
    w.all_ask_at_once(DESK, &payment).await?;
    let now = w.get(&format!("/v1/payments/{payment}")).await?;
    assert!(now["state"] == "unknown" && now["look"].is_string(), "nobody is told that the reader does not know it: {now}");
    assert!(!w.pay_at_reader(&reader, 0, PRICE).await?.went()?, "the reader was asked again before anybody looked");
    w.nights_without_word(4).await?;
    assert_eq!(taken(&w).await?, PRICE, "something else was taken while nobody knew");
    assert_eq!(w.told_others("payment.pending_long", &payment).await?, 1, "other programs hear once that nobody knows");
    w.deliver().await?;
    let now = w.get(&format!("/v1/payments/{payment}")).await?;
    assert!(now["state"] == "paid" && now["look"].is_null(), "the notice says that it was paid: {now}");
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}

/// The member looks for the card while staff try everything else.
#[tokio::test]
async fn nothing_else_is_taken_while_a_member_stands_at_the_reader() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    let other = w.add_reader(DOOR).await?;
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    w.at_reader(DOOR, vec![pays()]).await?;
    w.pay_at_reader(&reader, 0, PRICE).await?.went()?;
    w.charge(0, PRICE, None).await?.went()?;
    w.pay_at_reader(&other, 0, PRICE).await?.went()?;
    w.cash(0, PRICE).await?;
    w.minutes(2)?;
    w.bank(Event::FinishAtReader { device: DESK.into(), shopper: shopper(0) }).await?;
    w.days(8).await?;
    w.proven().await
}

/// The request got lost before the reader. That it does not know the payment is no proof, so somebody looks
/// at the provider and lets go of it. Then the member pays as usual.
#[tokio::test]
async fn a_request_that_never_reached_the_reader_takes_nothing() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![AtReader::Unreached, pays()]).await?;
    let payment = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    w.ask_again(&payment).await?;
    let now = w.get(&format!("/v1/payments/{payment}")).await?;
    let waits = (now["state"] == "sent" || now["state"] == "unknown") && now["look"].is_null();
    assert!(waits, "it may still reach the reader, and Harbor gives it up: {now}");
    w.minutes(6)?;
    w.ask_again(&payment).await?;
    let now = w.get(&format!("/v1/payments/{payment}")).await?;
    assert!(now["state"] == "unknown" && now["look"].is_string(), "nobody is told that the reader does not know it: {now}");
    assert!(!w.pay_at_reader(&reader, 0, PRICE).await?.went()?, "the reader was asked again before anybody looked");
    let let_go = Press::new(format!("/v1/payments/{payment}/let-go"), json!({ "looked_there": true, "reason": "It is not in the provider's records" }));
    let who = w.sign_in().await?;
    w.press(&who, &let_go).await?.done()?;
    w.pay_at_reader(&reader, 0, PRICE).await?.done()?;
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}

#[tokio::test]
async fn two_readers_at_once_take_one_payment() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    let other = w.add_reader(DOOR).await?;
    w.at_reader(DESK, vec![pays()]).await?;
    w.at_reader(DOOR, vec![pays()]).await?;
    let (a, b) = tokio::join!(w.pay_at_reader(&reader, 0, PRICE), w.pay_at_reader(&other, 0, PRICE));
    a?.went()?;
    b?.went()?;
    w.days(8).await?;
    w.proven().await
}

/// The other desk has not seen yet that the debt was paid.
#[tokio::test]
async fn a_debt_paid_at_one_reader_is_not_taken_at_another() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    let other = w.add_reader(DOOR).await?;
    w.at_reader(DESK, vec![pays()]).await?;
    w.at_reader(DOOR, vec![pays()]).await?;
    assert!(w.pay_at_reader(&reader, 0, PRICE).await?.went()?, "nobody could pay");
    w.deliver().await?;
    w.pay_at_reader(&other, 0, PRICE).await?.went()?;
    w.days(8).await?;
    w.proven().await
}

#[tokio::test]
async fn money_from_the_reader_is_given_back_once() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![pays()]).await?;
    let payment = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    // Only Harbor is left to refuse the second one.
    w.bank(Event::RefundsUnchecked).await?;
    assert!(w.refund(0, &payment, false).await?);
    w.refund(0, &payment, false).await?;
    w.days(8).await?;
    w.payout().await?;
    w.proven().await
}

/// Staff charged the card on file and saw no answer. Then they ask for a card at the desk.
#[tokio::test]
async fn a_reader_takes_nothing_while_a_charge_has_no_answer() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.next(0, vec![Next::LoseAnswer; 3]).await?;
    w.charge(0, PRICE, None).await?.done()?;
    w.at_reader(DESK, vec![pays()]).await?;
    assert!(!w.pay_at_reader(&reader, 0, PRICE).await?.went()?, "the reader was asked while the card may have been charged");
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}

/// The month is on its way from a bank account, which takes days, and the member stands at the desk.
#[tokio::test]
async fn a_reader_takes_nothing_while_a_debit_is_on_its_way() -> Result<()> {
    let mut w = World::open(vec![Member::debit()]).await?;
    let reader = w.add_reader(DESK).await?;
    w.bill().await?;
    w.at_reader(DESK, vec![pays()]).await?;
    assert!(!w.pay_at_reader(&reader, 0, PRICE).await?.went()?, "the reader was asked while a debit was on its way");
    w.bank(Event::Settle { payment: w.last_taken(0).await? }).await?;
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}

/// Harbor heard that the member was at it. Then they paid, the reader was reset, and the notice is late.
#[tokio::test]
async fn a_reader_that_was_reset_after_it_began_does_not_say_that_nothing_was_paid() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.days(2).await?;
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    w.pay_at_reader(&reader, 0, PRICE).await?.done()?;
    w.minutes(2)?;
    w.bank(Event::FinishAtReader { device: DESK.into(), shopper: shopper(0) }).await?;
    w.bank(Event::ReaderForgets { device: DESK.into() }).await?;
    w.nights_without_word(1).await?;
    w.days(8).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
}
