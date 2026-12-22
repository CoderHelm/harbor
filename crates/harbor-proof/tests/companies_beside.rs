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

/// Harbor runs somebody whose bills a company pays from April on, and has just billed April.
async fn a_company_was_billed(who: Option<&[usize]>, method: &str, answers: Vec<Next>) -> Result<(World, usize)> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(who, Stop::Really).await?;
    let company = w.company_pays(0, PRICE, method).await?;
    april_is_billed(&mut w, company, answers).await?;
    Ok((w, company))
}

/// Going back has to wait for the company's money, whether it is a debit or a lost answer.
async fn going_back_waits_for_a_company(who: Option<&[usize]>, method: &str, answers: Vec<Next>) -> Result<()> {
    let (mut w, company) = a_company_was_billed(who, method, answers).await?;
    ensure!(!w.ask_to_give_back().await?, "they were given back while the company's money was on its way");
    if method == "ach" {
        w.bank(Event::Settle { payment: w.last_taken(company).await? }).await?;
    }
    w.deliver().await?;
    w.give_back().await?;
    w.old_run().await?;
    w.proven().await
}

#[tokio::test]
async fn members_go_back_after_the_debit_of_their_company_arrived() -> Result<()> {
    going_back_waits_for_a_company(Some(&[0]), "ach", vec![]).await
}

#[tokio::test]
async fn members_go_back_after_the_charge_of_their_company_has_an_answer() -> Result<()> {
    going_back_waits_for_a_company(Some(&[0]), "visa", vec![Next::LoseAnswer; 3]).await
}

#[tokio::test]
async fn a_club_goes_back_after_the_debit_of_a_company_arrived() -> Result<()> {
    going_back_waits_for_a_company(None, "ach", vec![]).await
}

#[tokio::test]
async fn a_club_goes_back_after_the_charge_of_a_company_has_an_answer() -> Result<()> {
    going_back_waits_for_a_company(None, "visa", vec![Next::LoseAnswer; 3]).await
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
    ensure!(!w.ask_to_give_back().await?, "the child was given back while the parent's money was on its way");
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
    ensure!(!w.ask_to_give_back().await?, "they were given back while their own money was on its way");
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
    if w.hand_over(Some(&[0]), Stop::Really).await.is_err() {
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

/// A company pays everything for a member who comes to Harbor. Until somebody confirmed that the old
/// system stopped, it may still charge the member, so Harbor may not charge the company.
#[tokio::test]
async fn a_company_is_not_charged_before_its_member_was_confirmed() -> Result<()> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.switch(Some(&[0])).await?;
    let company = w.company_pays(0, PRICE, "visa").await?;
    w.until("2031-04-02", true).await?;
    w.harbor_tries_to_charge(company).await?;
    ensure!(harbor_took(&w, company).await? == 0, "the company was charged while the old system could still charge its member");
    w.hand_over(Some(&[0]), Stop::Really).await?;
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
