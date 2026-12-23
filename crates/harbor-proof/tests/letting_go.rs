//! Somebody says that the provider knows nothing of a payment, and Harbor stops waiting for it. They
//! can be wrong, and the provider's word can still come. A provider can also say yes twice.

use anyhow::{Context, Result, ensure};
use chrono::Days;
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::person::Press;
use harbor_proof::reader::AtReader;
use harbor_proof::world::{Member, PRICE, World, shopper};
use serde_json::{Value, json};

const DESK: &str = "V400m-100000001";
/// Long enough for every step the club takes about a debt by itself.
const ALL_STEPS: u32 = 12;

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap_or_default().to_string()
}

async fn taken(w: &World) -> Result<i64> {
    Ok(w.book().await?.charges.iter().filter(|c| c.state == State::Taken).map(|c| c.amount).sum())
}

async fn payment(w: &World, id: &str) -> Result<Value> {
    w.get(&format!("/v1/payments/{id}")).await
}

/// The member's card is refused for this month. Gives the reader on the desk.
async fn owes(w: &mut World) -> Result<String> {
    let reader = w.add_reader(DESK).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    Ok(reader)
}

fn let_go(payment: &str) -> Press {
    Press::new(format!("/v1/payments/{payment}/let-go"), json!({ "looked_there": true, "reason": "It is not in the provider's records" }))
}

async fn holds_the_card_to_it(w: &World) -> Result<()> {
    w.bank(Event::FinishAtReader { device: DESK.into(), shopper: shopper(0) }).await
}

/// The member pays at the reader and nobody hears of it: the reader is reset, and the notice is late.
/// Then somebody looks in the wrong place and lets go of the payment.
async fn wrongly_let_go(w: &World, reader: &str, amount: i64) -> Result<String> {
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    let paid = id(&w.pay_at_reader(reader, 0, amount).await?.done()?);
    w.minutes(2)?;
    holds_the_card_to_it(w).await?;
    w.bank(Event::ReaderForgets { device: DESK.into() }).await?;
    w.minutes(6)?;
    w.ask_again(&paid).await?;
    let who = w.sign_in().await?;
    w.press(&who, &let_go(&paid)).await?.done()?;
    ensure!(payment(w, &paid).await?["state"] == "missed", "Harbor still waits for what somebody let go of");
    ensure!(!w.to_decide(0).await?.is_empty(), "nobody is shown that this member is not charged by itself any more");
    Ok(paid)
}

/// The notice comes at last. From then on all goes its usual way.
async fn the_word_comes(mut w: World, paid: &str) -> Result<()> {
    w.deliver().await?;
    ensure!(payment(&w, paid).await?["state"] == "paid", "the provider's word came, and the payment is not paid");
    w.holds().await?;
    w.days(ALL_STEPS).await?;
    w.rest().await?;
    w.proven().await
}

/// Both days go by on which a step tries the card again.
/// Red until letting go holds back the payer and not only a stored card.
#[tokio::test]
async fn no_step_charges_a_card_after_a_wrong_let_go() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let paid = wrongly_let_go(&w, &reader, PRICE).await?;
    w.nights_without_word(9).await?;
    assert_eq!(taken(&w).await?, PRICE, "a step charged the card for what was paid at the reader");
    the_word_comes(w, &paid).await
}

/// The next month is billed before the word comes. That bill is on a list and waits as well.
/// Red until letting go holds back the payer and not only a stored card.
#[tokio::test]
async fn no_run_charges_a_card_after_a_wrong_let_go() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.days(27).await?;
    let reader = owes(&mut w).await?;
    let paid = wrongly_let_go(&w, &reader, PRICE).await?;
    w.nights_without_word(2).await?;
    assert_eq!(w.today()?.to_string(), "2031-04-01", "it is not the first day of the next month");
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    assert_eq!(taken(&w).await?, PRICE, "a run charged the card before anybody knew what was paid");
    ensure!(!w.lists_with(0).await?.is_empty(), "nobody is shown that the new month was not charged");
    the_word_comes(w, &paid).await
}

/// The first of three parts is paid at the reader a day early.
/// Red until letting go holds back the payer and not only a stored card.
#[tokio::test]
async fn no_part_of_a_bill_is_charged_after_a_wrong_let_go() -> Result<()> {
    const PART: i64 = 4_300;
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let (bill, today) = (w.bill_for(0).await?, w.today()?);
    let part = |amount: i64, days: u64| json!({ "amount_minor": amount, "due_on": today + Days::new(days) });
    let parts = json!({ "parts": [part(PART, 1), part(PART, 3), part(PRICE - 2 * PART, 5)] });
    w.post(&format!("/v1/invoices/{bill}/installments"), parts).await?.done()?;
    let paid = wrongly_let_go(&w, &reader, PART).await?;
    w.nights_without_word(1).await?;
    assert_eq!(taken(&w).await?, PART, "the part was charged by itself after it was paid at the reader");
    w.nights_without_word(8).await?;
    assert_eq!(taken(&w).await?, PART, "a part was charged by itself before anybody knew what was paid");
    the_word_comes(w, &paid).await
}

/// Nothing Harbor can do prevents the second payment here. A person has to see it on the day the word comes.
/// Red until letting go holds back the payer, so that there is something to allow.
#[tokio::test]
async fn a_word_that_comes_after_somebody_allowed_charges_is_seen_the_same_day() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let paid = wrongly_let_go(&w, &reader, PRICE).await?;
    let held = w.to_decide(0).await?;
    let about = held.iter().find_map(|f| f["payment_id"].as_str()).context("what is held back names no payment")?;
    let who = w.sign_in().await?;
    let allow = Press::new(format!("/v1/billing/failures/{about}"), json!({ "action": "allow", "reason": "They say that they did not pay" }));
    w.press(&who, &allow).await?.done()?;
    w.nights_without_word(4).await?;
    assert_eq!(taken(&w).await?, 2 * PRICE, "the card was not charged after somebody allowed it");
    w.paid_late(0, PRICE);
    w.deliver().await?;
    ensure!(payment(&w, &paid).await?["look"].is_string(), "nobody is asked to look at what was paid a second time");
    w.holds().await?;
    w.days(ALL_STEPS).await?;
    w.proven().await
}

/// Somebody presses, and the reader waits for a card at that moment.
async fn still_waits(w: &World, reader: &str, paid: &str) -> Result<()> {
    let who = w.sign_in().await?;
    w.press(&who, &let_go(paid)).await?.went()?;
    let now = payment(w, paid).await?;
    ensure!(now["state"] == "sent" || now["state"] == "unknown", "somebody let go of a payment while the reader waits for the card: {now}");
    ensure!(now["look"].is_null(), "the reader has it, and Harbor says that it does not: {now}");
    ensure!(!w.pay_at_reader(reader, 0, PRICE).await?.went()?, "the reader was asked a second time");
    Ok(())
}

/// The member still looks for the card, and somebody at the desk has had enough.
#[tokio::test]
async fn nobody_lets_go_while_a_reader_waits_for_the_card() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    let paid = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    w.minutes(6)?;
    w.ask_again(&paid).await?;
    still_waits(&w, &reader, &paid).await?;
    holds_the_card_to_it(&w).await?;
    the_word_comes(w, &paid).await
}

/// Harbor asks, and the reader has not heard of the payment. The message was slow, and arrives after that.
async fn reaches_the_reader_late(w: &World, reader: &str) -> Result<String> {
    w.at_reader(DESK, vec![AtReader::Slow]).await?;
    let paid = id(&w.pay_at_reader(reader, 0, PRICE).await?.done()?);
    w.minutes(6)?;
    w.ask_again(&paid).await?;
    ensure!(payment(w, &paid).await?["look"].is_string(), "nobody is told that the reader does not know it");
    w.bank(Event::ArrivesAtReader { device: DESK.into() }).await?;
    Ok(paid)
}

/// Red until Harbor asks the reader once more when somebody lets go.
#[tokio::test]
async fn nobody_lets_go_of_what_reached_the_reader_late() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let paid = reaches_the_reader_late(&w, &reader).await?;
    still_waits(&w, &reader, &paid).await?;
    holds_the_card_to_it(&w).await?;
    the_word_comes(w, &paid).await
}

/// The member has paid by then. The reader knows it, and the notice is still on its way.
/// Red until Harbor asks the reader once more when somebody lets go.
#[tokio::test]
async fn letting_go_of_what_the_reader_took_finds_it_paid() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let paid = reaches_the_reader_late(&w, &reader).await?;
    holds_the_card_to_it(&w).await?;
    let who = w.sign_in().await?;
    w.press(&who, &let_go(&paid)).await?.went()?;
    let now = payment(&w, &paid).await?;
    ensure!(now["state"] == "paid", "the reader says that it was paid, and somebody could let go of it: {now}");
    w.nights_without_word(9).await?;
    the_word_comes(w, &paid).await
}

/// Every notice comes twice, and that is nothing to look at. Then the provider takes the same payment
/// again under another number, and that is.
async fn taken_twice(mut w: World, paid: String) -> Result<()> {
    w.deliver().await?;
    let now = payment(&w, &paid).await?;
    ensure!(now["state"] == "paid" && now["look"].is_null(), "the same word twice is no second payment: {now}");
    let first = now["provider_ref"].as_str().context("a payment that was made has no number")?.to_string();
    w.bank(Event::TakenAgain { payment: first.clone() }).await?;
    w.paid_late(0, PRICE);
    w.deliver().await?;
    let now = payment(&w, &paid).await?;
    ensure!(now["look"].is_string(), "the provider took it twice, and nobody is asked to look: {now}");
    ensure!(now["provider_ref"] == first.as_str(), "the first payment has the number of the second: {now}");
    w.holds().await?;
    w.payout().await?;
    w.days(ALL_STEPS).await?;
    w.proven().await
}

/// Red until a second report of a paid payment is written down.
#[tokio::test]
async fn a_card_the_provider_charged_twice_is_seen_the_same_day() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.notices_come(2);
    w.bill().await?;
    let paid = id(&w.payment(0).await?);
    taken_twice(w, paid).await
}

/// Red until a second report of a paid payment is written down.
#[tokio::test]
async fn a_card_charged_twice_at_a_reader_is_seen_the_same_day() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.notices_come(2);
    let reader = owes(&mut w).await?;
    w.at_reader(DESK, vec![AtReader::Pays { shopper: shopper(0) }]).await?;
    let paid = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    taken_twice(w, paid).await
}
