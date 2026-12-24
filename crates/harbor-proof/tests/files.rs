//! Stories of files that come in over the import page at a club Harbor charges, while the power goes, a run is
//! going on, two people load at once, or somebody agreed to another file than the one that is loaded.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use harbor_proof::files::{Before, CHILDREN, MARCH, Newcomer, money};
use harbor_proof::relay::{Cut, places};
use harbor_proof::stopped::Saving;
use harbor_proof::world::{FINANCE, MANAGER, PRICE, World};
use serde_json::json;

/// Nobody bills in between, so this is about the load alone: no row is written twice, and none is left out.
#[tokio::test]
async fn a_load_goes_on_after_the_power_was_cut_anywhere() -> Result<()> {
    let w = World::with_three_payers().await?;
    let path = w.children_are_agreed_to().await?;
    let all = w.statements_to_load(&path).await?;
    w.children_are_billed_once().await.context("nothing was cut")?;
    let step = (all / places()).max(1);
    let (mut cut_off, mut tried) = (0, 0);
    for at in (1..=all).step_by(usize::try_from(step)?) {
        for cut in [Cut::Before(at), Cut::After(at)] {
            tried += 1;
            let place = || format!("the power was cut {cut:?} of {all}");
            let mut w = World::with_three_payers().await?;
            let path = w.children_are_agreed_to().await?;
            cut_off += u64::from(w.loads_through_a_power_cut(&path, cut).await.with_context(place)?);
            w.nothing_came_twice(6).await.with_context(place)?;
            w.children_are_billed_once().await.with_context(place)?;
        }
    }
    // The page that waits for the load counts as well, so the last places can be missed.
    ensure!(cut_off * 10 >= tried * 7, "the power went only {cut_off} times of {tried}");
    Ok(())
}

/// The memberships are in, and what makes them cheaper is not. Staff bill the month then. Harbor may say that
/// it waits for the load, or leave these people out until it is over. It may not charge them by half a file.
async fn billed_from_half_a_file(file: Before) -> Result<()> {
    let mut w = World::with_three_payers().await?;
    let path = w.children_are_agreed_to().await?;
    let standing = w.is_stopped_in_a_load(&path, file).await?;
    let billed = w.bills_unless_told_to_wait().await?;
    eprintln!("the load stood before {file:?}, and the month was {}", if billed { "billed" } else { "not billed" });
    w.nobody_paid_too_much(MARCH, &format!("Harbor billed them while the load stood before {file:?}, and had not read that Bea is frozen or Cal is free"))
        .await?;
    w.goes_on_loading(&path, standing).await?;
    w.nothing_came_twice(6).await?;
    w.children_are_billed_once().await
}

#[tokio::test]
async fn nobody_is_billed_before_their_freeze_is_loaded() -> Result<()> {
    billed_from_half_a_file(Before::Freezes).await
}

#[tokio::test]
async fn nobody_is_billed_before_their_free_month_is_loaded() -> Result<()> {
    billed_from_half_a_file(Before::PriceChanges).await
}

/// Two people start the run at once, and while it writes its bills both of them load the same export.
#[tokio::test]
async fn two_people_load_while_a_run_goes_on() -> Result<()> {
    let mut w = World::with_three_payers().await?;
    let first = w.children_are_agreed_to().await?;
    let second = w.sends(MANAGER, w.export(&CHILDREN)).await?;
    let run = w.preview().await?;
    let bills = w.hold(Saving::Bill).await?;
    let memberships = w.stands_before(Before::Memberships).await?;

    let start = json!({ "action": "start" });
    let (one, other) = tokio::join!(w.act_as(0, &run, start.clone()), w.act_as(1, &run, start));
    ensure!(one.is_ok() || other.is_ok(), "two people started the run, and neither could: {one:?}, {other:?}");
    w.who_waits(Saving::Bill).await?;
    let (one, other) = tokio::join!(w.presses_load(FINANCE, &first), w.presses_load(MANAGER, &second));
    ensure!(one? || other?, "two people pressed Load, and neither could");
    // One of them can also wait for the run, and then it does not come this far.
    let there = w.who_stands(Before::Memberships, Duration::from_secs(15)).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    eprintln!("{} of two loads came to the memberships", there.len().max(w.who_stands(Before::Memberships, Duration::ZERO).await?.len()));
    tokio::try_join!(bills.let_go(), memberships.goes_on())?;

    w.finished(&run).await?;
    w.nobody_paid_too_much([PRICE; 3], "The preview of this run knew nothing of the children").await?;
    w.is_loaded(FINANCE, &first).await?;
    w.is_loaded(MANAGER, &second).await?;
    w.nothing_came_twice(6).await?;
    w.children_are_billed_once().await
}

/// Somebody agreed to what one file said. The next file has the same number and says something else.
async fn an_old_yes(now: Newcomer) -> Result<()> {
    let agreed = Newcomer::of(0, "Bea");
    let mut w = World::with_three_payers().await?;
    let path = w.sends(FINANCE, w.export(&[agreed])).await?;
    ensure!(w.asks_about(&path, &agreed).await?, "nobody was asked about the first file");
    w.says_yes(FINANCE, &path).await?;

    let path = w.sends(MANAGER, w.export(&[now])).await?;
    let asked = w.asks_about(&path, &now).await?;
    ensure!(w.presses_load(MANAGER, &path).await?, "the load did not begin");
    w.is_loaded(MANAGER, &path).await?;
    w.bills_unless_told_to_wait().await?;
    let why = format!("Somebody agreed to {agreed:?}, and nobody to {now:?}");
    w.nobody_paid_too_much([PRICE; 3], &why).await?;
    ensure!(asked, "NOBODY IS ASKED AGAIN: {why}");

    // Now somebody agrees to this one, and it is billed as it says.
    let path = w.sends(MANAGER, w.export(&[now])).await?;
    w.says_yes(MANAGER, &path).await?;
    w.presses_load(MANAGER, &path).await?;
    w.is_loaded(MANAGER, &path).await?;
    w.bills_unless_told_to_wait().await?;
    let mut owe = [PRICE; 3];
    owe[now.payer] += now.price.replace('.', "").parse::<i64>()?;
    w.nobody_paid_too_much(owe, &format!("Somebody agreed to {now:?}")).await?;
    let paid = w.paid_in_all(now.payer).await?;
    ensure!(paid == owe[now.payer], "LEFT OUT: Ada{} paid {} and owes {}", now.payer, money(paid), money(owe[now.payer]));
    w.owes_besides(now.payer, owe[now.payer] - PRICE);
    w.proven().await
}

#[tokio::test]
async fn a_yes_to_another_price_is_no_yes() -> Result<()> {
    an_old_yes(Newcomer { price: "1290.00", ..Newcomer::of(0, "Bea") }).await
}

#[tokio::test]
async fn a_yes_to_another_payer_is_no_yes() -> Result<()> {
    an_old_yes(Newcomer::of(1, "Bea")).await
}

#[tokio::test]
async fn a_yes_to_another_first_day_is_no_yes() -> Result<()> {
    an_old_yes(Newcomer { starts: "2031-03-01", ..Newcomer::of(0, "Bea") }).await
}

/// The same file again is what somebody agreed to, however often it comes.
#[tokio::test]
async fn a_yes_holds_for_the_same_file() -> Result<()> {
    let w = World::with_three_payers().await?;
    w.children_are_agreed_to().await?;
    let path = w.sends(MANAGER, w.export(&CHILDREN)).await?;
    let waits = w.waits_in(&path).await?;
    ensure!(waits.is_empty(), "ASKED AGAIN about what somebody has answered: {waits:?}");
    ensure!(w.presses_load(MANAGER, &path).await?, "the load did not begin");
    w.is_loaded(MANAGER, &path).await?;
    w.children_are_billed_once().await
}
