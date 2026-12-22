//! Stories of somebody else who pays, a company or a parent, while a club or some of its members
//! change hands. Whoever has money on its way must be dealt with before the other system may charge.

use anyhow::{Result, ensure};
use harbor_proof::bank::{Event, Next};
use harbor_proof::beside::Stop;
use harbor_proof::world::{KEY, Member, PRICE, World};

/// Harbor bills April, and one of the payers gets these answers.
async fn april_is_billed(w: &mut World, payer: usize, answers: Vec<Next>) -> Result<()> {
    w.until("2031-04-02", true).await?;
    w.next(payer, answers).await?;
    let run = w.approved_preview().await?;
    w.act(&run, serde_json::json!({ "action": "start", "first": 1 })).await?;
    if w.run_in(&run, &["paused", "done"]).await?["state"] == "paused" {
        w.act(&run, serde_json::json!({ "action": "resume" })).await?;
    }
    w.finished_without_word(&run).await
}

/// Going back has to wait for the company's money, whether it is a debit or a lost answer. A company
/// moves with the whole club, so the club goes back.
async fn going_back_waits_for_a_company(method: &str, answers: Vec<Next>) -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(None, Stop::Really).await?;
    let company = w.company_pays(0, PRICE, method).await?;
    april_is_billed(&mut w, company, answers).await?;
    w.going_back_waits_for(company).await?;
    if method == "ach" {
        w.bank(Event::Settle { payment: w.last_taken(company).await? }).await?;
    }
    w.deliver().await?;
    w.give_back().await?;
    w.old_run().await?;
    w.proven().await
}

#[tokio::test]
async fn a_club_goes_back_after_the_debit_of_a_company_arrived() -> Result<()> {
    going_back_waits_for_a_company("ach", vec![]).await
}

#[tokio::test]
async fn a_club_goes_back_after_the_charge_of_a_company_has_an_answer() -> Result<()> {
    going_back_waits_for_a_company("visa", vec![Next::LoseAnswer; 3]).await
}

/// Whether some could not move because somebody else pays for them. Any other reason ends the story.
fn somebody_else_pays(said: Result<()>, name: &str) -> Result<bool> {
    let Err(why) = said else { return Ok(false) };
    let said = format!("{why:#}");
    ensure!(said.contains("409") && said.contains(&format!("{name} pays for these people too")), "it was refused for another reason: {said}");
    Ok(true)
}

/// Harbor never charges a company for some of the members, so they wait for the whole club.
#[tokio::test]
async fn a_few_members_do_not_move_without_their_company() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    let turn = w.switch(Some(&[0])).await?;
    let company = w.company_pays(0, PRICE, "visa").await?;
    let name = format!("Company{company}");
    let said = w.hand_over(Some(&[0]), Stop::Really).await;
    ensure!(somebody_else_pays(said, &name)?, "a member was confirmed whose company the old system still charges");
    w.unswitch(&turn).await?;
    let said = w.switch(Some(&[0])).await.map(drop);
    ensure!(somebody_else_pays(said, &name)?, "a member moved without the company that pays for them");
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.follow().await?;
    w.proven().await
}

/// A company begins to pay for somebody who moved some time ago, while the rest of the club did not.
/// Harbor may refuse that. When it does not, the month is billed to the company or a list names it.
/// This is red as long as Harbor lets the company begin and then bills nobody.
#[tokio::test]
async fn a_company_that_begins_to_pay_for_a_moved_member_is_refused_or_billed() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    if let Err(why) = w.company_pays(0, PRICE, "visa").await {
        let said = format!("{why:#}");
        ensure!(said.contains("was answered 409") || said.contains("was answered 422"), "it went wrong instead of being refused: {said}");
        eprintln!("the company could not begin to pay: {said}");
    }
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.follow().await?;
    w.proven().await
}

/// A parent and a child came to Harbor one after the other, and only the child goes back. The parent
/// pays a part for the child, so the child has to wait for the parent's money.
async fn a_child_waits_for_a_parent(parent: Member, answers: Vec<Next>) -> Result<()> {
    let debit = parent.method == "ach";
    let mut w = World::open_beside(vec![Member::card(), parent]).await?;
    w.hand_over(Some(&[1]), Stop::Really).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.split(0, 1, 2_900).await?;
    april_is_billed(&mut w, 1, answers).await?;
    w.going_back_waits_for(1).await?;
    if debit {
        w.bank(Event::Settle { payment: w.last_taken(1).await? }).await?;
    }
    w.deliver().await?;
    w.give_back().await?;
    w.old_run().await?;
    w.proven().await
}

#[tokio::test]
async fn a_child_goes_back_after_the_charge_of_a_parent_has_an_answer() -> Result<()> {
    a_child_waits_for_a_parent(Member::card(), vec![Next::LoseAnswer; 3]).await
}

#[tokio::test]
async fn a_child_goes_back_after_the_debit_of_a_parent_arrived() -> Result<()> {
    a_child_waits_for_a_parent(Member::debit(), vec![]).await
}

#[tokio::test]
async fn a_member_goes_back_after_their_charge_has_an_answer() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    april_is_billed(&mut w, 0, vec![Next::LoseAnswer; 3]).await?;
    w.going_back_waits_for(0).await?;
    w.deliver().await?;
    w.give_back().await?;
    w.old_run().await?;
    w.proven().await
}

/// Harbor charged this much of a payer since the story began.
async fn harbor_took(w: &World, n: usize) -> Result<i64> {
    let id = w.shopper(n);
    Ok(w.book().await?.charges.iter().filter(|c| c.shopper == id && c.asked_by == KEY).map(|c| c.amount).sum())
}

/// The child comes to Harbor and the parent stays, and the parent pays a part for the child. The
/// old system knows nothing of that part, and Harbor may not charge the parent for it.
#[tokio::test]
async fn a_child_comes_while_the_old_system_still_charges_the_parent() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    let turn = w.switch(Some(&[0])).await?;
    w.split(0, 1, 2_900).await?;
    let said = w.hand_over(Some(&[0]), Stop::Really).await;
    if somebody_else_pays(said, "Ada1 Moss")? {
        // Then the two come together, as anybody would do who reads that answer.
        w.unswitch(&turn).await?;
        w.hand_over(Some(&[0, 1]), Stop::Really).await?;
    }
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.follow().await?;
    w.proven().await
}

/// A company pays everything for a member of a club that comes to Harbor. Until somebody confirmed that the old
/// system stopped, it may still charge the member, so Harbor may not charge the company.
#[tokio::test]
async fn a_company_is_not_charged_before_its_club_was_confirmed() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.switch(None).await?;
    let company = w.company_pays(0, PRICE, "visa").await?;
    w.until("2031-04-02", true).await?;
    w.harbor_tries_to_charge(company).await?;
    ensure!(harbor_took(&w, company).await? == 0, "the company was charged while the old system could still charge its member");
    w.hand_over(None, Stop::Really).await?;
    w.days(1).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.follow().await?;
    w.proven().await
}

/// The parent came earlier and Harbor charges them. The child comes now, and until somebody confirmed
/// that the old system stopped, the parent may not be charged for the child as well.
#[tokio::test]
async fn a_parent_is_not_charged_for_a_child_who_was_not_confirmed() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(Some(&[1]), Stop::Really).await?;
    w.switch(Some(&[0])).await?;
    w.split(0, 1, 2_900).await?;
    w.until("2031-04-02", true).await?;
    w.harbor_run().await?;
    let taken = harbor_took(&w, 1).await?;
    ensure!(taken <= PRICE, "{taken} was taken from the parent, and the old system could still charge the child");
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.days(1).await?;
    w.harbor_run().await?;
    w.old_run().await?;
    w.follow().await?;
    w.proven().await
}
