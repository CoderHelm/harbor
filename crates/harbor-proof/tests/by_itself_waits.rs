//! What cannot be right in a month waits for a person, and the preview says what the card is asked for.

use anyhow::{Result, ensure};
use harbor_proof::by_itself::{APRIL, FAR_TOO_MUCH, a_month_waits_for_a_person, a_person_starts_it, stays_so};
use harbor_proof::stopped::Saving;
use harbor_proof::while_asked::Instead;
use harbor_proof::world::{FINANCE, Member, PRICE, World, causes, causes_between, string};
use serde_json::json;

/// Harbor cannot write one of the bills. The others do not wait for it, and the next day it is made up for.
#[tokio::test]
async fn one_who_is_set_aside_is_billed_once_the_day_after() -> Result<()> {
    causes_between("this story refuses it", 1, 12)?;
    causes("A billing run left out some payers", 1)?;
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    w.refuses(Saving::Bill, 1).await?;
    w.is_after_the_hour_by(1).await?;
    w.is_billed_without_one(APRIL).await?;
    w.refuses_nothing().await?;
    w.paid_months([2, 1, 2]).await?;
    ensure!(w.left_out().await? == [(APRIL.to_string(), 1)], "one of them is not billed, and the page says {:?}", w.left_out().await?);
    w.holds().await?;
    ensure!(w.runs_by_itself(APRIL).await?.len() == 1, "they were tried again on the same day");

    w.days(1).await?;
    w.is_billed_afterwards(APRIL).await?;
    w.paid_months([2; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    ensure!(w.left_out().await?.is_empty(), "everybody is billed, and the page says {:?}", w.left_out().await?);
    w.days(2).await?;
    ensure!(w.runs_by_itself(APRIL).await?.len() == 2, "nobody is left, and Harbor billed again: {:?}", w.runs_by_itself(APRIL).await?);
    stays_so(w, [2; 3]).await
}

/// Somebody typed a zero too many. That member is charged nothing until a person has said that it is right.
#[tokio::test]
async fn an_amount_far_too_high_waits_for_a_person_and_is_charged_once() -> Result<()> {
    causes("A price or a bill in the next billing run is far above the usual", 1)?;
    causes("A billing run left out some payers", 1)?;
    let mut w = World::that_bills_by_itself(3).await?;
    let price = json!({ "kind": "price", "price_minor": FAR_TOO_MUCH, "price_reason": "staff_override" });
    w.pays_from_april(1, price, FAR_TOO_MUCH).await?;
    w.until_the_last_of_march().await?;
    w.is_after_the_hour_by(1).await?;
    let run = string(&w.is_billed_by_itself(APRIL).await?, "/id");
    w.paid_months([2, 1, 2]).await?;
    w.holds().await?;
    w.days(2).await?;
    w.paid_months([2, 1, 2]).await?;

    let item = w.in_run(&run, 1).await?;
    ensure!(item["state"] == "held" && item["note"].is_string(), "nobody is told why this one waits: {item}");
    let key = w.says_it_is_right(0, &run, &item).await?;
    ensure!(key.status == 403, "a key said that an amount is right: {} {}", key.status, key.body);
    let other = json!({ "id": item["id"], "total_minor": PRICE });
    let said = w.says_it_is_right(FINANCE, &run, &other).await?;
    ensure!((400..500).contains(&said.status) && said.status != 401, "somebody said yes to another amount: {} {}", said.status, said.body);
    w.paid_months([2, 1, 2]).await?;

    // Two presses at once.
    let (one, two) = tokio::try_join!(w.says_it_is_right(FINANCE, &run, &item), w.says_it_is_right(FINANCE, &run, &item))?;
    let mut both = [one.status, two.status];
    both.sort_unstable();
    ensure!(both == [200, 409], "one yes is enough: {} {}, {} {}", one.status, one.body, two.status, two.body);
    w.finished(&run).await?;
    w.run_in(&run, &["done"]).await?;
    w.paid_months([2, 11, 2]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    stays_so(w, [2, 11, 2]).await
}

#[tokio::test]
async fn a_month_far_above_the_last_one_charges_nobody_until_a_person_starts_it() -> Result<()> {
    let (w, run) = a_month_waits_for_a_person().await?;
    a_person_starts_it(w, &run).await
}

/// It is April, and a person has worked it out. Some of the three have a price with a zero too many.
async fn april_is_ready(too_much: &[usize], approve: bool) -> Result<(World, String)> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    for n in too_much {
        let price = json!({ "kind": "price", "price_minor": FAR_TOO_MUCH, "price_reason": "staff_override" });
        w.pays_from_april(*n, price, FAR_TOO_MUCH).await?;
    }
    until_april(&mut w).await?;
    let run = if approve { w.preview_to_approve().await? } else { w.preview().await? };
    Ok((w, run))
}

async fn until_april(w: &mut World) -> Result<()> {
    while w.today()? < APRIL.parse()? {
        w.days(1).await?;
    }
    Ok(())
}

/// A person starts the run while one amount waits for an answer. That is no answer, and neither is an approval.
async fn whoever_waits_stays_out(approve: bool) -> Result<()> {
    let (mut w, run) = april_is_ready(&[1], approve).await?;
    if approve {
        w.act_as(1, &run, json!({ "action": "approve" })).await?;
    }
    w.act(&run, json!({ "action": "start" })).await?;
    w.finished(&run).await?;
    w.run_in(&run, &["done"]).await?;
    w.paid_months([2, 1, 2]).await?;
    w.holds().await?;
    w.days(1).await?;
    w.paid_months([2, 1, 2]).await?;

    let item = w.in_run(&run, 1).await?;
    ensure!(item["state"] == "held" && item["note"].is_string(), "nobody is told why this one waits: {item}");
    let said = w.says_it_is_right(FINANCE, &run, &item).await?;
    ensure!(said.status == 200, "nobody can say that the amount is right: {} {}", said.status, said.body);
    w.finished(&run).await?;
    w.run_in(&run, &["done"]).await?;
    w.paid_months([2, 11, 2]).await?;
    stays_so(w, [2, 11, 2]).await
}

#[tokio::test]
async fn a_start_by_a_person_leaves_out_whoever_waits_until_somebody_says_yes() -> Result<()> {
    whoever_waits_stays_out(false).await
}

#[tokio::test]
async fn an_approval_is_no_answer_for_whoever_waits() -> Result<()> {
    whoever_waits_stays_out(true).await
}

/// Nobody would be left, so the start is refused and says why. After the answers everybody is billed once.
#[tokio::test]
async fn a_run_in_which_everybody_waits_does_not_start() -> Result<()> {
    let (mut w, run) = april_is_ready(&[0, 1, 2], false).await?;
    let said = w.presses_start(&run).await?;
    ensure!(
        said.status == 409 && said.body.to_string().contains("waits for an answer"),
        "everybody waits, and Start was answered {}: {}",
        said.status,
        said.body
    );
    w.paid_months([1; 3]).await?;
    for n in 0..3 {
        let item = w.in_run(&run, n).await?;
        ensure!(item["state"] == "new", "the start was refused, and Ada{n} is {item}");
        let said = w.says_it_is_right(FINANCE, &run, &item).await?;
        ensure!(said.status == 200, "nobody can say that the amount is right: {} {}", said.status, said.body);
    }
    w.paid_months([1; 3]).await?;
    w.presses_start(&run).await?.done()?;
    w.finished(&run).await?;
    w.paid_months([11; 3]).await?;
    stays_so(w, [11; 3]).await
}

const CREDIT: i64 = 5_000;

/// Ada0 buys a gift card in cash. Gives its code.
async fn a_gift_card_is_there(w: &mut World) -> Result<String> {
    let (code, bill) = w.sell_gift_card(0, PRICE).await?;
    let cash = w.prepares(0, Instead::ByHand("cash"), PRICE, &bill).await?;
    w.settles(0, &cash).await?.done()?;
    Ok(code)
}

/// Ada1 owes nothing and takes a part of the gift card as credit.
async fn gets_credit(w: &mut World, code: &str) -> Result<()> {
    let said = w.presses_gift_card(FINANCE, 1, code, json!({ "amount_minor": CREDIT, "more_than_owed": true })).await?;
    w.gift_card_went_as_credit(&said, 1, 0, (CREDIT, PRICE - CREDIT), CREDIT)
}

async fn shows_for_ada1(w: &World, run: &str, charged: i64) -> Result<()> {
    let item = w.in_run(run, 1).await?;
    let shown = (item["total_minor"].as_i64(), item["credit_used_minor"].as_i64(), item["charged_minor"].as_i64());
    ensure!(shown == (Some(PRICE), Some(PRICE - charged), Some(charged)), "the card is asked for {charged}, and the preview shows {shown:?}");
    Ok(())
}

/// The preview says what the card is asked for once credit has paid its part, and that is what it is asked for.
#[tokio::test]
async fn a_preview_shows_what_is_charged_after_credit() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    let code = a_gift_card_is_there(&mut w).await?;
    gets_credit(&mut w, &code).await?;
    until_april(&mut w).await?;
    let run = w.preview().await?;
    shows_for_ada1(&w, &run, PRICE - CREDIT).await?;
    w.presses_start(&run).await?.done()?;
    w.finished(&run).await?;
    ensure!(w.last_amount(1).await? == Some(PRICE - CREDIT), "the preview showed {}, and {:?} was taken", PRICE - CREDIT, w.last_amount(1).await?);
    w.rest().await?;
    w.proven().await
}

/// Credit that comes between the preview and the start pays first, so the card is asked for less than was shown, and never more.
#[tokio::test]
async fn credit_that_comes_after_the_preview_pays_before_the_card() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    let code = a_gift_card_is_there(&mut w).await?;
    until_april(&mut w).await?;
    let run = w.preview().await?;
    shows_for_ada1(&w, &run, PRICE).await?;
    gets_credit(&mut w, &code).await?;
    w.got_credit_since(&run, 1, CREDIT);
    w.presses_start(&run).await?.done()?;
    w.finished(&run).await?;
    ensure!(w.last_amount(1).await? == Some(PRICE - CREDIT), "{CREDIT} of credit was there, and {:?} was taken", w.last_amount(1).await?);
    let stands = w.stands(1).await?;
    ensure!((stands.owes, stands.credit) == (0, 0), "April is paid, and Ada1 stands at {stands:?}");
    w.rest().await?;
    w.proven().await
}

/// The preview counted on credit that paid for a locker since. The card would be asked for more than was shown, so it is not
/// asked at all until the month is worked out again.
#[tokio::test]
async fn credit_that_is_gone_after_the_preview_charges_nobody_more_than_it_showed() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    let code = a_gift_card_is_there(&mut w).await?;
    gets_credit(&mut w, &code).await?;
    until_april(&mut w).await?;
    let run = w.preview().await?;
    shows_for_ada1(&w, &run, PRICE - CREDIT).await?;
    w.rents_a_locker(1, CREDIT).await?;
    let stands = w.stands(1).await?;
    ensure!((stands.owes, stands.credit) == (0, 0), "credit did not pay the locker, so this story shows nothing: {stands:?}");
    w.presses_start(&run).await?.done()?;
    w.finished(&run).await?;
    w.paid_months([2, 1, 2]).await?;
    let item = w.in_run(&run, 1).await?;
    ensure!(item["invoice_id"].is_null() && item["note"].is_string(), "nobody is told why this one was not billed: {item}");
    let again = w.bill().await?;
    ensure!(again != run, "the month was not worked out again");
    w.paid_months([2; 3]).await?;
    stays_so(w, [2; 3]).await
}
