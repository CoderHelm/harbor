//! Stories of payers who cannot be charged for a moment, because another payment or a page of
//! theirs is open just then. Afterwards they are charged once, and nobody presses a button for it.

use std::time::Duration;

use anyhow::{Result, ensure};
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::reader::AtReader;
use harbor_proof::world::{Member, PRICE, World};
use serde_json::json;

const DESK: &str = "V400m-100000001";
const CARD: i64 = 5_000;
/// Long enough for every step the club takes about a debt by itself.
const ALL_STEPS: u32 = 12;

async fn taken(w: &World, n: usize) -> Result<i64> {
    let shopper = w.shopper(n);
    Ok(w.book().await?.charges.iter().filter(|c| c.shopper == shopper && c.state == State::Taken).map(|c| c.amount).sum())
}

/// One payer: a member, or a company that pays all of a member's bills.
async fn payer(company: bool) -> Result<(World, usize)> {
    let mut w = World::open(vec![Member::card()]).await?;
    let n = if company { w.company_pays(0, PRICE, "visa").await? } else { 0 };
    Ok((w, n))
}

/// Somebody stands at the reader for a gift card while the run wants the month.
async fn at_the_reader_during_a_run(company: bool, pays: bool) -> Result<()> {
    let (mut w, n) = payer(company).await?;
    let reader = w.add_reader(DESK).await?;
    w.sell_gift_card(n, CARD).await?;
    let run = w.preview().await?;
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    ensure!(w.pay_at_reader(&reader, n, CARD).await?.went()?, "the reader was not asked");
    w.act(&run, json!({ "action": "start" })).await?;
    w.until_quiet(Duration::from_secs(5)).await?;
    w.minutes(2)?;
    let then = if pays { Event::FinishAtReader { device: DESK.into(), shopper: w.shopper(n) } } else { Event::NobodyAtReader { device: DESK.into() } };
    w.bank(then).await?;
    w.days(ALL_STEPS).await?;
    w.rest().await?;
    assert_eq!(taken(&w, n).await?, PRICE + CARD, "the month and the gift card, each once");
    w.proven().await
}

#[tokio::test]
async fn a_member_who_leaves_the_reader_is_charged_for_the_month() -> Result<()> {
    at_the_reader_during_a_run(false, false).await
}

#[tokio::test]
async fn a_member_who_pays_something_else_at_the_reader_is_charged_for_the_month() -> Result<()> {
    at_the_reader_during_a_run(false, true).await
}

#[tokio::test]
async fn a_company_at_the_reader_is_charged_for_the_month() -> Result<()> {
    at_the_reader_during_a_run(true, false).await
}

/// The day of a retry comes while the payer looks for another card, and then leaves.
async fn at_the_reader_when_a_step_is_due(company: bool, pays: bool) -> Result<()> {
    let (mut w, n) = payer(company).await?;
    let reader = w.add_reader(DESK).await?;
    w.next(n, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    w.days(2).await?;
    w.at_reader(DESK, vec![AtReader::Waits]).await?;
    let asked = w.pay_at_reader(&reader, n, PRICE).await?.done()?;
    w.days(1).await?;
    let then = if pays { Event::FinishAtReader { device: DESK.into(), shopper: w.shopper(n) } } else { Event::NobodyAtReader { device: DESK.into() } };
    w.bank(then).await?;
    if !pays {
        // The member was there for a whole day, and by the next night the reader has forgotten the
        // payment. Harbor would then wait for a person, so staff ask once before that.
        w.minutes(6)?;
        w.ask_again(asked["id"].as_str().unwrap_or_default()).await?;
    }
    w.days(ALL_STEPS).await?;
    w.rest().await?;
    assert_eq!(taken(&w, n).await?, PRICE);
    w.proven().await
}

#[tokio::test]
async fn a_debt_is_tried_again_after_a_member_left_the_reader() -> Result<()> {
    at_the_reader_when_a_step_is_due(false, false).await
}

/// The provider's word comes a day late, and by then the reader has forgotten the payment. That is no
/// word that nothing was paid.
#[tokio::test]
async fn a_debt_paid_at_the_reader_on_the_day_of_a_step_is_paid_once() -> Result<()> {
    at_the_reader_when_a_step_is_due(false, true).await
}

#[tokio::test]
async fn a_debt_of_a_company_is_tried_again_after_it_left_the_reader() -> Result<()> {
    at_the_reader_when_a_step_is_due(true, false).await
}

/// The member leaves on the same day and nobody at the desk asks what became of it. Harbor asks by
/// itself while the reader still knows, and then tries the card.
#[tokio::test]
async fn harbor_alone_charges_whoever_left_the_reader() -> Result<()> {
    for company in [false, true] {
        let (mut w, n) = payer(company).await?;
        let reader = w.add_reader(DESK).await?;
        w.next(n, vec![Next::Refuse("12".into())]).await?;
        w.bill().await?;
        w.days(2).await?;
        w.at_reader(DESK, vec![AtReader::Waits]).await?;
        w.pay_at_reader(&reader, n, PRICE).await?.done()?;
        w.minutes(6)?;
        w.bank(Event::NobodyAtReader { device: DESK.into() }).await?;
        w.days(2).await?;
        assert_eq!(taken(&w, n).await?, PRICE, "nobody pressed anything, and after two days the month was not taken once");
        w.days(ALL_STEPS).await?;
        w.rest().await?;
        assert_eq!(taken(&w, n).await?, PRICE, "the month was taken again later");
        w.proven().await?;
    }
    Ok(())
}

/// A page for a new card is open during the run, and nobody ever types one in.
#[tokio::test]
async fn an_open_page_for_a_new_card_does_not_lose_the_month() -> Result<()> {
    for company in [false, true] {
        let (mut w, n) = payer(company).await?;
        w.open_page(w.account(n), "card").await?;
        w.bill().await?;
        w.days(ALL_STEPS).await?;
        w.rest().await?;
        assert_eq!(taken(&w, n).await?, PRICE);
        w.proven().await?;
    }
    Ok(())
}

/// The answer to a press at the desk is lost, and the run comes before anybody knows.
#[tokio::test]
async fn a_charge_without_an_answer_only_puts_the_month_off() -> Result<()> {
    for company in [false, true] {
        let (mut w, n) = payer(company).await?;
        w.sell_gift_card(n, CARD).await?;
        let run = w.preview().await?;
        w.next(n, vec![Next::LoseAnswer; 3]).await?;
        w.charge(n, CARD, None).await?.went()?;
        w.act(&run, json!({ "action": "start" })).await?;
        w.until_quiet(Duration::from_secs(15)).await?;
        w.days(ALL_STEPS).await?;
        w.rest().await?;
        assert_eq!(taken(&w, n).await?, PRICE + CARD, "the month and the gift card, each once");
        w.proven().await?;
    }
    Ok(())
}
