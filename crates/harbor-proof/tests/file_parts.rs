//! Files that change who pays a part of a membership, or a freeze, at a club that Harbor charges. Nothing of it is
//! charged before a person has said yes to exactly that.

use anyhow::{Context, Result, ensure};
use harbor_proof::file_parts::{AGREED, Bill, Pays, half_a_freeze};
use harbor_proof::files::{Before, MARCH};
use harbor_proof::world::{FINANCE, PRICE, World, list, string};
use serde_json::Value;

/// What a month costs the three with the children, once nobody is frozen and nothing is free.
const LATER: [i64; 3] = [2 * PRICE; 3];

/// The question about one membership, and that it shows the old and the new of this.
fn shown(asked: &[Value], number: &str, what: &str, was: &str, is: &str) -> Result<()> {
    let question = asked.iter().find(|a| a["number"] == number).with_context(|| format!("NOBODY IS ASKED about {is} in place of {was}: {asked:?}"))?;
    let change = list(&question["differs"]).iter().find(|c| c["what"] == what);
    let change = change.with_context(|| format!("THE QUESTION DOES NOT SAY that {what} changes: {question}"))?;
    let (before, now) = (string(change, "/before"), string(change, "/now"));
    ensure!(before.contains(was) && now.contains(is), "THE OLD AND THE NEW are not both shown, {was} and {is}: {change}");
    Ok(())
}

/// The next file has the bill otherwise, and nobody answers. March and April are billed as before, with and without overwriting.
async fn waits_for_a_yes(next: Bill, was: &str, is: &str) -> Result<()> {
    for over in [false, true] {
        let w = World::with_a_shared_bill().await?;
        let asked = w.loads_without_a_yes(w.files_with(&next)?, over).await?;
        let place = || format!("CHANGED WITHOUT A YES, from {was} to {is}, with{} overwriting", if over { "" } else { "out" });
        w.both_months_are_billed(AGREED.owes(true), AGREED.owes(false)).await.with_context(place)?;
        shown(&asked, "M1", "shared", was, is)?;
    }
    Ok(())
}

#[tokio::test]
async fn another_amount_waits_for_a_yes() -> Result<()> {
    waits_for_a_yes(Bill { pays: Some(Pays::Amount(6_000)), ..AGREED }, "50.00", "60.00").await
}

#[tokio::test]
async fn a_percentage_waits_for_a_yes() -> Result<()> {
    waits_for_a_yes(Bill { pays: Some(Pays::Percent(25)), ..AGREED }, "50.00", "25%").await
}

#[tokio::test]
async fn another_payer_of_a_part_waits_for_a_yes() -> Result<()> {
    waits_for_a_yes(Bill { by: 2, ..AGREED }, "Ada0", "Ada2").await
}

#[tokio::test]
async fn the_last_day_of_a_part_waits_for_a_yes() -> Result<()> {
    waits_for_a_yes(Bill { only_in_march: true, ..AGREED }, "50.00", "2031-03-31").await
}

#[tokio::test]
async fn a_part_that_is_gone_from_the_files_waits_for_a_yes() -> Result<()> {
    waits_for_a_yes(Bill { pays: None, ..AGREED }, "50.00", "nobody").await
}

const BOTH: Bill = Bill { price: 14_900, pays: Some(Pays::Amount(7_000)), ..AGREED };

#[tokio::test]
async fn a_price_and_a_part_wait_for_a_yes_together() -> Result<()> {
    waits_for_a_yes(BOTH, "50.00", "70.00").await
}

/// Somebody sees both in one question and says yes once.
#[tokio::test]
async fn a_price_and_a_part_change_together_after_one_yes() -> Result<()> {
    let w = World::with_a_shared_bill().await?;
    let asked = w.agrees_to(w.files_with(&BOTH)?).await?;
    ensure!(asked.len() == 1, "one membership changes, and a person is asked {} times: {asked:?}", asked.len());
    shown(&asked, "M1", "shared", "50.00", "70.00")?;
    shown(&asked, "M1", "price", "129.00", "149.00")?;
    w.both_months_are_billed(BOTH.owes(true), BOTH.owes(false)).await
}

/// Somebody agreed to 60.00 and did not load it. The next file says 70.00.
#[tokio::test]
async fn a_yes_to_one_part_is_no_yes_to_another() -> Result<()> {
    let w = World::with_a_shared_bill().await?;
    let path = w.sends_files(FINANCE, w.files_with(&Bill { pays: Some(Pays::Amount(6_000)), ..AGREED })?).await?;
    w.says_yes(FINANCE, &path).await?;
    let asked = w.loads_without_a_yes(w.files_with(&Bill { pays: Some(Pays::Amount(7_000)), ..AGREED })?, false).await?;
    w.both_months_are_billed(AGREED.owes(true), AGREED.owes(false)).await.context("CHARGED BY AN OLD YES, or by none")?;
    shown(&asked, "M1", "shared", "50.00", "70.00")
}

/// The price somebody agreed to is written and the part is not. Nobody is billed until the load is over, and then as agreed.
#[tokio::test]
async fn nobody_is_billed_between_a_price_and_its_part() -> Result<()> {
    let mut w = World::with_a_shared_bill().await?;
    let path = w.sends_files(FINANCE, w.files_with(&BOTH)?).await?;
    w.says_yes(FINANCE, &path).await?;
    w.is_stopped_in_a_load(&path, Before::Parts).await?;
    let billed = w.bills_unless_told_to_wait().await?;
    w.nobody_paid_too_much([0; 3], "The load stood between a price and who pays it").await?;
    ensure!(!billed, "BILLED BY HALF A FILE: a run went through while the load stood between a price and who pays it");
    w.goes_on_loading(&path).await?;
    w.both_months_are_billed(BOTH.owes(true), BOTH.owes(false)).await
}

/// March is billed already when the files change price and part. April is billed by what the question showed: the new part
/// when it names it, and the old one when it says that this stays.
#[tokio::test]
async fn a_yes_after_a_bill_is_charged_as_the_question_showed_it() -> Result<()> {
    let mut w = World::with_a_shared_bill().await?;
    w.bill().await?;
    let march = AGREED.owes(true);
    w.everybody_paid(march).await?;
    let asked = w.agrees_after_a_bill(w.files_with(&BOTH)?).await?;
    let question = asked.iter().find(|a| a["number"] == "M1").with_context(|| format!("NOBODY IS ASKED: {asked:?}"))?;
    let named = list(&question["shared"]).iter().any(|p| p["amount_minor"] == 7_000);
    let told = named || question["stays"].to_string().contains("70.00") || question["stays"].to_string().contains("7000");
    ensure!(told, "NOBODY IS TOLD that the files have another part, which this yes does not change: {question}");
    eprintln!("the question {} the new part: {question}", if named { "names" } else { "does not name" });
    let april = if named { BOTH } else { Bill { pays: AGREED.pays, ..BOTH } }.owes(false);
    w.april_is_billed(march, april).await.with_context(|| format!("NOT CHARGED AS THE QUESTION SHOWED IT: {question}"))
}

// ------------------------------------------------------------------------------------------------ freezes

/// Nobody answers, and Bea pays nothing for March.
async fn a_freeze_waits(until: Option<&str>, is: &str) -> Result<()> {
    let w = World::with_a_freeze().await?;
    let asked = w.loads_without_a_yes(w.files_with_a_freeze(until), false).await?;
    w.both_months_are_billed(MARCH, LATER).await.context("DAYS OF A FREEZE WERE CHARGED WITHOUT A YES")?;
    shown(&asked, "M-Bea", "freezes", "2031-03-31", is)
}

#[tokio::test]
async fn a_freeze_that_gets_shorter_waits_for_a_yes() -> Result<()> {
    a_freeze_waits(Some("2031-03-15"), "2031-03-15").await
}

#[tokio::test]
async fn a_freeze_that_is_gone_from_the_files_waits_for_a_yes() -> Result<()> {
    a_freeze_waits(None, "none").await
}

/// Somebody agreed that Bea comes back on the sixteenth. Those days are charged once.
#[tokio::test]
async fn the_days_a_freeze_loses_are_charged_after_a_yes() -> Result<()> {
    let w = World::with_a_freeze().await?;
    w.agrees_to(w.files_with_a_freeze(Some("2031-03-15"))).await?;
    w.both_months_are_billed(half_a_freeze(), LATER).await
}

/// A longer freeze takes nothing from anybody, so it is saved without a question.
#[tokio::test]
async fn a_longer_freeze_is_saved_at_once() -> Result<()> {
    let w = World::with_a_freeze().await?;
    let asked = w.loads_without_a_yes(w.files_with_a_freeze(Some("2031-04-30")), false).await?;
    ensure!(asked.is_empty(), "nothing costs more, and a person is asked: {asked:?}");
    w.both_months_are_billed(MARCH, [LATER[0] - PRICE, LATER[1], LATER[2]]).await
}

/// Somebody pays 50.00 dollars a month of it, and the files have the membership in euros now. Nobody can say yes to that.
#[tokio::test]
async fn a_currency_that_a_fixed_part_does_not_have_gets_no_yes() -> Result<()> {
    let w = World::with_a_shared_bill().await?;
    const ROW: &str = "\nM1,L1,C1,P1,active,2030-08-01,2031-02-28,129.00,USD\n";
    let path = w.sends_files(FINANCE, w.own_files_with(ROW, &ROW.replace("USD", "EUR"))?).await?;
    let asked = w.waits_in(&path).await?;
    let said = w.says_yes_to(&path, &asked).await?;
    ensure!(said.status == 409, "A PART IN DOLLARS of a price in euros was agreed to: {} {}", said.status, said.body);
    ensure!(asked.iter().any(|a| a["number"] == "M1" && !a["cannot"].is_null()), "THE QUESTION DOES NOT SAY that this cannot be: {asked:?}");
    w.both_months_are_billed(AGREED.owes(true), AGREED.owes(false)).await
}
