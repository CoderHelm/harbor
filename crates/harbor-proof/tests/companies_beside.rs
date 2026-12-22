//! Stories of a company that pays while a club, or some of its members, change hands. Whoever has
//! money on its way must be dealt with before the other system may charge.

use anyhow::{Result, ensure};
use harbor_proof::bank::{Event, Next};
use harbor_proof::beside::Stop;
use harbor_proof::world::{Member, PRICE, World};

/// Harbor runs somebody whose bills a company pays from April on, and has just billed April.
async fn a_company_was_billed(who: Option<&[usize]>, method: &str, answers: Vec<Next>) -> Result<(World, usize)> {
    let mut w = World::open_beside(vec![Member::card(); 2]).await?;
    w.hand_over(who, Stop::Really).await?;
    let company = w.company_pays(0, PRICE, method).await?;
    w.until("2031-04-02", true).await?;
    w.next(company, answers).await?;
    let run = w.approved_preview().await?;
    w.act(&run, serde_json::json!({ "action": "start", "first": 1 })).await?;
    if w.run_in(&run, &["paused", "done"]).await?["state"] == "paused" {
        w.act(&run, serde_json::json!({ "action": "resume" })).await?;
    }
    w.finished_without_word(&run).await?;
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
