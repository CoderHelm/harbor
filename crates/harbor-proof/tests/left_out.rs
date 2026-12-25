//! Stories of a payer who cannot be billed or charged with the others. They stand where somebody sees
//! them, nobody else waits for them, and in the end they pay the same month once.

use anyhow::{Result, ensure};
use chrono::Datelike;
use harbor_proof::bank::State;
use harbor_proof::stopped::Saving;
use harbor_proof::world::{Member, PRICE, World, causes};
use serde_json::json;

const MARCH: &str = "2031-03-01";

/// How often the provider took money from a member.
async fn taken(w: &World, n: usize) -> Result<usize> {
    let shopper = w.shopper(n);
    Ok(w.book().await?.charges.iter().filter(|c| c.shopper == shopper && c.state == State::Taken).count())
}

async fn each_paid(w: &World, months: [usize; 3]) -> Result<()> {
    let mut paid = [0; 3];
    for (n, times) in paid.iter_mut().enumerate() {
        *times = taken(w, n).await?;
    }
    assert_eq!(paid, months, "how many months each of them paid");
    Ok(())
}

/// The club has two accounts at the provider, and Harbor is connected to the other one.
#[tokio::test]
async fn a_card_in_another_account_of_the_club_is_never_asked_for() -> Result<()> {
    let mut w = World::open(vec![Member::with_a_card_elsewhere(), Member::card()]).await?;
    w.bill().await?;
    w.days(8).await?;
    ensure!(!w.charge(0, PRICE, None).await?.went()?, "the desk was let charge a card that this account does not hold");
    let debt = w.debt(0).await?;
    let why = debt["cannot_charge"].as_str().unwrap_or_default();
    ensure!(debt["needs_person"] == true && why.contains("another account of the club"), "nobody is told why this card is not charged: {debt}");
    assert_eq!(debt["due_minor"], PRICE, "what is shown to be owed");
    let book = w.book().await?;
    ensure!(book.not_held.is_empty(), "the provider was asked to charge what it does not hold: {:?}", book.not_held);
    assert_eq!((taken(&w, 0).await?, taken(&w, 1).await?, book.charges.len()), (0, 1, 1), "only the other member's card is charged");
    w.holds().await?;

    w.new_card(0).await?;
    w.rest().await?;
    assert_eq!(taken(&w, 0).await?, 1, "the new card pays the month once");
    w.days(8).await?;
    assert_eq!((taken(&w, 0).await?, taken(&w, 1).await?), (1, 1), "each month once, also later");
    let book = w.book().await?;
    ensure!(book.not_held.is_empty(), "the old card was asked for after all: {:?}", book.not_held);
    w.proven().await
}

/// Three members, and the run of March came no further at the second of them. Harbor tried by itself, then
/// somebody let it go on, and it left them out so that the month could end.
async fn one_is_left_out(saving: Saving) -> Result<World> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let run = w.preview().await?;
    w.refuses(saving, 1).await?;
    w.act(&run, json!({ "action": "start" })).await?;
    let now = w.gives_up(&run).await?;
    ensure!(now["failure"].is_string(), "the run waits for somebody and does not say why: {now}");
    each_paid(&w, [1, 0, 1]).await?;
    w.act(&run, json!({ "action": "resume" })).await?;
    w.finished(&run).await?;
    let now = w.run_in(&run, &["done"]).await?;
    assert_eq!(now["left_over"], 1, "the run has to say that it left somebody out: {now}");
    each_paid(&w, [1, 0, 1]).await?;
    w.holds().await?;
    w.refuses_nothing().await?;
    Ok(w)
}

#[tokio::test]
async fn whoever_a_run_left_out_is_billed_for_the_same_month_once() -> Result<()> {
    causes("this story refuses it", 6)?;
    let mut w = one_is_left_out(Saving::Bill).await?;
    let march = vec![(MARCH.to_string(), 1)];
    assert_eq!(w.left_out().await?, march, "the page Billing has to say who is not billed");
    // Nobody is billed without a preview somebody looked at.
    w.days(3).await?;
    each_paid(&w, [1, 0, 1]).await?;
    assert_eq!(w.left_out().await?, march, "they are still not billed");
    w.holds().await?;

    for _ in 0..2 {
        w.bill().await?;
        each_paid(&w, [1, 1, 1]).await?;
        ensure!(w.left_out().await?.is_empty(), "everybody is billed, and the page Billing says something else");
    }
    w.rest().await?;
    each_paid(&w, [1, 1, 1]).await?;
    w.proven().await
}

/// Two months go by in which nobody bills anybody, and then all three are billed one after the other.
#[tokio::test]
async fn whoever_a_run_left_out_can_still_be_billed_two_months_later() -> Result<()> {
    causes("this story refuses it", 6)?;
    let mut w = one_is_left_out(Saving::Bill).await?;
    while w.today()?.month() < 5 {
        w.days(1).await?;
    }
    assert_eq!(w.left_out().await?, [(MARCH.to_string(), 1)], "the page Billing has to say who is not billed");
    for (day, months) in [(MARCH, [1, 1, 1]), ("2031-04-01", [2, 2, 2]), ("2031-05-01", [3, 3, 3])] {
        w.bill_month(day.parse()?).await?;
        each_paid(&w, months).await?;
        // A card is not charged for two runs on one day.
        w.days(1).await?;
    }
    ensure!(w.left_out().await?.is_empty(), "everybody is billed, and the page Billing says something else");
    w.rest().await?;
    each_paid(&w, [3, 3, 3]).await?;
    w.proven().await
}

/// They have their bill, and only the charge could not be saved. No second bill is needed for that.
#[tokio::test]
async fn whoever_is_billed_and_was_not_charged_pays_once_by_themselves() -> Result<()> {
    causes("this story refuses it", 6)?;
    let mut w = one_is_left_out(Saving::Charge).await?;
    ensure!(w.left_out().await?.is_empty(), "they are billed, and the page Billing says something else");
    w.days(2).await?;
    each_paid(&w, [1, 1, 1]).await?;
    w.bill().await?;
    w.rest().await?;
    each_paid(&w, [1, 1, 1]).await?;
    w.proven().await
}
