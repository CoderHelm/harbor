//! Somebody says that the provider knows nothing of a payment, and Harbor stops waiting for it. They
//! can be wrong, and the provider's word can still come. A provider can also say yes twice.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use chrono::{Days, TimeDelta};
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::person::Press;
use harbor_proof::reader::AtReader;
use harbor_proof::world::{Member, PRICE, World, says, shopper};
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
async fn pays_unnoticed(w: &World, reader: &str, amount: i64) -> Result<String> {
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    let paid = id(&w.pay_at_reader(reader, 0, amount).await?.done()?);
    w.until_asked_to_the_end(&paid).await?;
    w.minutes(2)?;
    holds_the_card_to_it(w).await?;
    w.bank(Event::ReaderForgets { device: DESK.into() }).await?;
    w.ask_again(&paid).await?;
    Ok(paid)
}

/// Harbor sent the payment to the reader two minutes ago, for the last time. For five minutes it can still be on its way, so
/// whoever lets go before that is refused, and nothing is written. After them it goes. Asking what became of it takes no
/// money, so that is not counted.
async fn after_five_minutes(w: &World, payment_id: &str, press: &Press) -> Result<()> {
    let who = w.sign_in().await?;
    let waits = payment(w, payment_id).await?["state"].clone();
    let held = w.to_decide(0).await?.len();
    for minutes in [2, 4] {
        let said = w.press(&who, press).await?;
        ensure!(said.status == 409, "{minutes} minutes after it was sent somebody let go: {} {}", said.status, said.body);
        ensure!(said.body["detail"].as_str().is_some_and(|why| why.contains("the provider about this")), "nobody is told why: {}", said.body);
        ensure!(payment(w, payment_id).await?["state"] == waits, "it was refused, and Harbor does not wait for the payment any more");
        ensure!(w.to_decide(0).await?.len() == held, "it was refused, and the member is held back as if somebody had let go");
        assert_eq!(w.told_others("payment.let_go", payment_id).await?, 0, "it was refused, and other programs are told that somebody let go");
        w.minutes(2)?;
    }
    w.press(&who, press).await?.done()?;
    assert_eq!(w.told_others("payment.let_go", payment_id).await?, 1, "other programs are told once that somebody let go");
    Ok(())
}

/// The same, and then somebody looks in the wrong place and lets go of the payment.
async fn wrongly_let_go(w: &World, reader: &str, amount: i64) -> Result<String> {
    let paid = pays_unnoticed(w, reader, amount).await?;
    after_five_minutes(w, &paid, &let_go(&paid)).await?;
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
#[tokio::test]
async fn no_part_of_a_bill_is_charged_after_a_wrong_let_go() -> Result<()> {
    const PART: i64 = 4_300;
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let (bill, today) = (w.bill_for(0).await?, w.today()?);
    let part = |amount: i64, days: u64| json!({ "amount_minor": amount, "due_on": today + Days::new(days) });
    let parts = json!({ "parts": [part(PART, 1), part(PART, 3), part(PRICE - 2 * PART, 5)] });
    w.at_the_desk(&format!("/v1/invoices/{bill}/installments"), parts).await?.done()?;
    let paid = wrongly_let_go(&w, &reader, PART).await?;
    w.nights_without_word(1).await?;
    assert_eq!(taken(&w).await?, PART, "the part was charged by itself after it was paid at the reader");
    w.nights_without_word(8).await?;
    assert_eq!(taken(&w).await?, PART, "a part was charged by itself before anybody knew what was paid");
    the_word_comes(w, &paid).await
}

/// Nothing Harbor can do prevents the second payment here. A person has to see it on the day the word comes.
#[tokio::test]
async fn a_word_that_comes_after_somebody_allowed_charges_is_seen_the_same_day() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.nobody_sends_word();
    let reader = owes(&mut w).await?;
    let paid = wrongly_let_go(&w, &reader, PRICE).await?;
    let held = w.to_decide(0).await?;
    let about = held.iter().find_map(|f| f["payment_id"].as_str()).context("what is held back names no payment")?;
    let who = w.sign_in().await?;
    let allow = Press::new(format!("/v1/billing/failures/{about}"), json!({ "action": "allow", "reason": "They say that they did not pay" }));
    w.press(&who, &allow).await?.done()?;
    w.nights_without_word(4).await?;
    assert_eq!(taken(&w).await?, 2 * PRICE, "the card was not charged after somebody allowed it");
    w.was_silent_for_long().await?;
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
#[tokio::test]
async fn letting_go_of_what_the_reader_took_finds_it_paid() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.nobody_sends_word();
    let reader = owes(&mut w).await?;
    let paid = reaches_the_reader_late(&w, &reader).await?;
    holds_the_card_to_it(&w).await?;
    let who = w.sign_in().await?;
    w.press(&who, &let_go(&paid)).await?.went()?;
    let now = payment(&w, &paid).await?;
    ensure!(now["state"] == "paid", "the reader says that it was paid, and somebody could let go of it: {now}");
    w.nights_without_word(9).await?;
    w.was_silent_for_long().await?;
    the_word_comes(w, &paid).await
}

/// Harbor was down for so long that the reader has forgotten the payment. The member left without paying,
/// and nobody can know that but a person. Until they say so the member is listed, and neither a run nor
/// a step charges anything. Then all that is owed is charged once.
#[tokio::test]
async fn what_a_reader_forgot_while_harbor_was_down_waits_for_a_person() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.days(27).await?;
    let reader = owes(&mut w).await?;
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    let asked = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    w.minutes(2)?;
    w.bank(Event::NobodyAtReader { device: DESK.into() }).await?;
    w.is_down_for(3).await?;
    w.days(1).await?;
    let look = says(&payment(&w, &asked).await?);
    ensure!(look.contains("let go of it"), "nobody is told what to do about it: {look:?}");
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.until_quiet(Duration::from_secs(5)).await?;
    w.days(8).await?;
    assert_eq!(taken(&w).await?, 0, "something was charged while nobody knew what became of the payment at the reader");
    ensure!(!w.lists_with(0).await?.is_empty(), "this member is on no list");
    let who = w.sign_in().await?;
    w.press(&who, &let_go(&asked)).await?.done()?;
    w.nights_without_word(2).await?;
    assert_eq!(taken(&w).await?, 0, "somebody let go of it, and nobody had allowed a charge yet");
    let who = w.sign_in().await?;
    let allow = Press::new(format!("/v1/billing/failures/{asked}"), json!({ "action": "allow", "reason": "They left without paying" }));
    w.press(&who, &allow).await?.done()?;
    w.days(ALL_STEPS).await?;
    w.rest().await?;
    assert_eq!(taken(&w).await?, 2 * PRICE, "both months are owed, each once");
    w.holds().await?;
    assert_eq!(w.told_others("payment.pending_long", &asked).await?, 1, "other programs are told once that it hangs");
    w.proven().await
}

fn let_go_without_an_answer(payment: &str) -> Press {
    let body = json!({ "looked_there": true, "no_answer": true, "reason": "It is not in the provider's records" });
    Press::new(format!("/v1/payments/{payment}/let-go"), body)
}

/// The reader is off the network when somebody lets go of a payment it took. They are told so, and
/// have to say that they know. They are wrong, so nothing else may be taken until the word comes.
#[tokio::test]
async fn a_silent_reader_is_no_proof_that_nobody_paid() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let paid = pays_unnoticed(&w, &reader, PRICE).await?;
    // Six minutes after it was sent nothing can still be on its way, and that the reader does not know it counts.
    w.minutes(4)?;
    w.ask_again(&paid).await?;
    ensure!(payment(&w, &paid).await?["look"].is_string(), "nobody is told that the reader does not know it");
    w.bank(Event::ReaderSilent { device: DESK.into(), silent: true }).await?;
    let who = w.sign_in().await?;
    let said = w.press(&who, &let_go(&paid)).await?;
    ensure!(said.status == 422 && said.body["field"] == "no_answer", "nobody was told that the reader gives no answer: {}, {}", said.status, said.body);
    ensure!(payment(&w, &paid).await?["state"] == "unknown", "Harbor let go of it all the same");
    assert_eq!(w.told_others("payment.let_go", &paid).await?, 0, "it was refused, and other programs are told that somebody let go");
    w.press(&who, &let_go_without_an_answer(&paid)).await?.done()?;
    assert_eq!(w.told_others("payment.let_go", &paid).await?, 1, "other programs are told once that somebody let go");
    ensure!(!w.to_decide(0).await?.is_empty(), "nobody is shown that this member is not charged by itself any more");
    w.nights_without_word(9).await?;
    assert_eq!(taken(&w).await?, PRICE, "the card was charged for what was paid at the reader");
    the_word_comes(w, &paid).await
}

/// Saying in advance that the reader gives no answer does not help when it does give one.
#[tokio::test]
async fn nobody_talks_over_a_reader_that_answers() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let paid = reaches_the_reader_late(&w, &reader).await?;
    let who = w.sign_in().await?;
    ensure!(!w.press(&who, &let_go_without_an_answer(&paid)).await?.went()?, "somebody let go of a payment while the reader waits for the card");
    still_waits(&w, &reader, &paid).await?;
    holds_the_card_to_it(&w).await?;
    the_word_comes(w, &paid).await
}

/// What was taken from the member or is on its way, in cents.
async fn asked_for(w: &World) -> Result<i64> {
    Ok(w.book().await?.charges.iter().filter(|c| matches!(c.state, State::Taken | State::Pending)).map(|c| c.amount).sum())
}

/// A payment of the month was made by itself, and somebody lets go of it after `days` without a word.
async fn month_wrongly_let_go(w: &mut World, days: u32) -> Result<String> {
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    let paid = id(&w.payment(0).await?);
    w.nights_without_word(days).await?;
    let who = w.sign_in().await?;
    w.press(&who, &let_go(&paid)).await?.done()?;
    w.nights_without_word(9).await?;
    assert_eq!(asked_for(w).await?, PRICE, "the month was asked for again after somebody let go of it");
    ensure!(!w.to_decide(0).await?.is_empty(), "nobody is shown that this member is not charged by itself any more");
    Ok(paid)
}

/// The card on file was charged, and every answer about it gets lost.
#[tokio::test]
async fn a_card_on_file_is_not_charged_again_after_a_wrong_let_go() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::LoseAnswer; 200]).await?;
    let paid = month_wrongly_let_go(&mut w, 3).await?;
    the_word_comes(w, &paid).await
}

/// The bank takes longer than anybody waits for it, and pays in the end.
#[tokio::test]
async fn a_bank_account_is_not_charged_again_after_a_wrong_let_go() -> Result<()> {
    let mut w = World::open(vec![Member::debit()]).await?;
    w.nobody_sends_word();
    let paid = month_wrongly_let_go(&mut w, 11).await?;
    w.was_silent_for_long().await?;
    w.bank(Event::Settle { payment: w.last_taken(0).await? }).await?;
    the_word_comes(w, &paid).await
}

fn found(payment: &str, number: Option<&str>) -> Press {
    Press::new(format!("/v1/payments/{payment}/found"), json!({ "provider_ref": number, "reason": "It is in the provider's records" }))
}

/// Somebody found it at the provider and says its number, right or with a slip in it. Then nobody lets
/// go of it, nothing else is taken, and the provider's own word decides.
#[tokio::test]
async fn what_somebody_found_at_the_provider_is_paid_once() -> Result<()> {
    for slip in [false, true] {
        let mut w = World::open(vec![Member::card()]).await?;
        let reader = owes(&mut w).await?;
        let paid = pays_unnoticed(&w, &reader, PRICE).await?;
        let number = if slip { "PSP9999999999999".to_string() } else { w.last_taken(0).await? };
        let press = found(&paid, Some(&number));
        let key = w.key(&["billing.read", "billing.write", "settings.manage"]).await?;
        w.refused_to_a_key(&key, &press).await?;
        let who = w.sign_in().await?;
        w.minutes(11)?;
        w.has_to_prove_again(&who, &press).await?;
        let who = w.sign_in().await?;
        w.press(&who, &press).await?.done()?;
        ensure!(!w.press(&who, &let_go(&paid)).await?.went()?, "somebody let go of what was found at the provider");
        w.ask_again(&paid).await?;
        ensure!(!w.pay_at_reader(&reader, 0, PRICE).await?.went()?, "the reader was asked again for what was found at the provider");
        let now = payment(&w, &paid).await?;
        ensure!(now["state"] == "unknown" && now["look"].is_string(), "a person's word is not the provider's, and somebody still has to look: {now}");
        w.nights_without_word(9).await?;
        assert_eq!(taken(&w).await?, PRICE, "the card was charged for what was found at the provider");
        the_word_comes(w, &paid).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_number_that_was_a_mistake_is_taken_back() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let of_another = w.last_asked_for(0).await?;
    w.at_reader(DESK, vec![AtReader::Unreached, AtReader::Pays { shopper: shopper(0) }]).await?;
    let lost = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    w.until_asked_to_the_end(&lost).await?;
    w.minutes(2)?;
    w.ask_again(&lost).await?;
    let who = w.sign_in().await?;
    for wrong in ["", of_another.as_str()] {
        ensure!(!w.press(&who, &found(&lost, Some(wrong))).await?.went()?, "{wrong:?} was taken for the number of this payment");
    }
    w.press(&who, &found(&lost, Some("PSP9999999999999"))).await?.done()?;
    ensure!(!w.press(&who, &let_go(&lost)).await?.went()?, "somebody let go of what was found at the provider");
    w.press(&who, &found(&lost, None)).await?.done()?;
    after_five_minutes(&w, &lost, &let_go(&lost)).await?;
    w.pay_at_reader(&reader, 0, PRICE).await?.done()?;
    w.days(ALL_STEPS).await?;
    assert_eq!(taken(&w).await?, PRICE);
    w.proven().await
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

#[tokio::test]
async fn a_card_the_provider_charged_twice_is_seen_the_same_day() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.notices_come(2);
    w.bill().await?;
    w.holds().await?;
    let paid = id(&w.payment(0).await?);
    taken_twice(w, paid).await
}

#[tokio::test]
async fn a_card_charged_twice_at_a_reader_is_seen_the_same_day() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.notices_come(2);
    let reader = owes(&mut w).await?;
    w.at_reader(DESK, vec![AtReader::Pays { shopper: shopper(0) }]).await?;
    let paid = id(&w.pay_at_reader(&reader, 0, PRICE).await?.done()?);
    taken_twice(w, paid).await
}

/// The clock was a day ahead when the reader was asked, and somebody set it right. The mark of that question is of
/// tomorrow, so nobody lets go before tomorrow and five minutes. Until then they are told why, and nothing is charged.
#[tokio::test]
async fn a_clock_that_ran_ahead_holds_nobody_for_good() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let reader = owes(&mut w).await?;
    let paid = pays_unnoticed(&w, &reader, PRICE).await?;
    ensure!(w.questions_were_asked_ahead(TimeDelta::days(1))? > 0, "no question left a mark, so this story shows nothing");
    // It was sent two minutes ago, so its mark ends in a day and three minutes.
    for (minutes, when) in [(0, "with a mark of tomorrow"), (23 * 60, "an hour before the mark ends"), (60, "in its last five minutes")] {
        w.minutes(minutes)?;
        let who = w.sign_in().await?;
        let said = w.press(&who, &let_go(&paid)).await?;
        ensure!(said.status == 409, "somebody let go of a payment {when}: {} {}", said.status, said.body);
        ensure!(said.body["detail"].as_str().is_some_and(|d| d.contains("the provider about this")), "nobody is told why: {}", said.body);
        ensure!(payment(&w, &paid).await?["state"] == "unknown", "Harbor said no {when}, and does not wait for it any more");
        assert_eq!(taken(&w).await?, PRICE, "something else was charged {when}");
    }
    w.minutes(6)?;
    let who = w.sign_in().await?;
    let said = w.press(&who, &let_go(&paid)).await?;
    ensure!(said.status == 200, "nobody can let go of it after the time of the mark: {} {}", said.status, said.body);
    ensure!(payment(&w, &paid).await?["state"] == "missed", "Harbor still waits for what somebody let go of");
    w.nights_without_word(9).await?;
    assert_eq!(taken(&w).await?, PRICE, "a card was charged for what was paid at the reader");
    the_word_comes(w, &paid).await
}
