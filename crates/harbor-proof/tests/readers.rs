//! Stories of the card reader at the desk. A member whose card on file was refused comes in to pay.

use anyhow::Result;
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::reader::AtReader;
use harbor_proof::world::{Member, PRICE, World, shopper};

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

/// The request got lost before the reader. Once that is certain, the member pays as usual.
#[tokio::test]
async fn a_request_that_never_reached_the_reader_takes_nothing() -> Result<()> {
    let (mut w, reader) = somebody_owes().await?;
    w.at_reader(DESK, vec![AtReader::Unreached, pays()]).await?;
    let payment = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    w.ask_again(&payment).await?;
    let now = w.get(&format!("/v1/payments/{payment}")).await?["state"].clone();
    assert!(now == "sent" || now == "unknown", "it may still reach the reader, and Harbor calls it {now}");
    w.minutes(6)?;
    w.ask_again(&payment).await?;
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
