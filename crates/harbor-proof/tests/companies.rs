//! Stories in which a company pays, and there is no person behind the payer.

use anyhow::{Result, ensure};
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::relay::Cut;
use harbor_proof::world::{FINANCE, Member, PRICE, World};

const PART: i64 = 10_000;

/// A member, and a company that pays a part of the bills.
async fn with_a_company(method: &str) -> Result<(World, usize)> {
    let mut w = World::open(vec![Member::card()]).await?;
    let company = w.company_pays(0, PART, method).await?;
    Ok((w, company))
}

async fn taken_from(w: &World, n: usize) -> Result<i64> {
    let shopper = w.shopper(n);
    Ok(w.book().await?.charges.iter().filter(|c| c.shopper == shopper && c.state == State::Taken).map(|c| c.amount).sum())
}

#[tokio::test]
async fn a_company_and_a_member_each_pay_their_part_once() -> Result<()> {
    let (mut w, company) = with_a_company("visa").await?;
    w.bill().await?;
    w.rest().await?;
    assert_eq!((taken_from(&w, 0).await?, taken_from(&w, company).await?), (PRICE - PART, PART));
    w.proven().await
}

#[tokio::test]
async fn a_company_pays_all_of_it() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let company = w.company_pays(0, PRICE, "visa").await?;
    w.bill().await?;
    w.rest().await?;
    assert_eq!((taken_from(&w, 0).await?, taken_from(&w, company).await?), (0, PRICE));
    w.proven().await
}

#[tokio::test]
async fn a_company_with_an_empty_card_is_tried_again() -> Result<()> {
    let (mut w, company) = with_a_company("visa").await?;
    w.next(company, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    ensure!(!w.lists_with(company).await?.is_empty(), "a company that did not pay is on no list");
    w.days(8).await?;
    w.rest().await?;
    assert_eq!(taken_from(&w, company).await?, PART);
    w.proven().await
}

#[tokio::test]
async fn an_answer_about_a_company_gets_lost() -> Result<()> {
    let (mut w, company) = with_a_company("visa").await?;
    w.next(company, vec![Next::LoseAnswer; 3]).await?;
    let run = w.preview().await?;
    w.act(&run, serde_json::json!({ "action": "start" })).await?;
    w.finished_without_word(&run).await?;
    ensure!(!w.lists_with(company).await?.is_empty(), "nobody is shown that the company's charge has no answer");
    w.charge(company, PART, None).await?.went()?;
    w.cash(company, PART).await?;
    w.deliver().await?;
    w.rest().await?;
    w.proven().await
}

#[tokio::test]
async fn a_debit_of_a_company_is_taken_back_by_its_bank() -> Result<()> {
    let (mut w, company) = with_a_company("sepadirectdebit").await?;
    w.bill().await?;
    ensure!(!w.lists_with(company).await?.is_empty(), "nobody is shown that the company's debit is on its way");
    let payment = w.last_taken(company).await?;
    w.bank(Event::Settle { payment: payment.clone() }).await?;
    w.days(2).await?;
    w.bank(Event::Chargeback { payment, reason: "R29 Corporate customer advises not authorized".into() }).await?;
    w.bar(company, "the company did not agree to a debit of it")?;
    w.deliver().await?;
    ensure!(!w.lists_with(company).await?.is_empty(), "a company whose money went back is on no list");
    w.days(8).await?;
    w.rest().await?;
    w.proven().await
}

#[tokio::test]
async fn a_company_loses_a_dispute() -> Result<()> {
    let (mut w, company) = with_a_company("visa").await?;
    w.bill().await?;
    let payment = w.last_taken(company).await?;
    w.bank(Event::Chargeback { payment: payment.clone(), reason: "10.4 Other fraud".into() }).await?;
    w.bar(company, "the company disputed a charge on it")?;
    w.deliver().await?;
    w.bank(Event::DisputeLost { payment }).await?;
    w.deliver().await?;
    ensure!(!w.lists_with(company).await?.is_empty(), "a company whose money went back is on no list");
    w.days(8).await?;
    w.proven().await
}

#[tokio::test]
async fn a_company_gets_its_money_back_once() -> Result<()> {
    let (mut w, company) = with_a_company("visa").await?;
    w.bill().await?;
    let payment = w.payment(company).await?["id"].as_str().unwrap_or_default().to_string();
    let bill = w.bill_of(&payment).await?;
    ensure!(w.refund(company, &payment, false).await?, "the refund was refused");
    w.refund(company, &payment, false).await?;
    w.post_as(FINANCE, &format!("/v1/invoices/{bill}/credit"), serde_json::json!({ "reason": "Agreed with the manager" })).await?.went()?;
    w.deliver().await?;
    w.rest().await?;
    w.proven().await
}

#[tokio::test]
async fn a_company_is_charged_once_when_the_power_was_cut() -> Result<()> {
    for at in [10, 25, 40, 55, 70, 85, 100, 115] {
        let (mut w, company) = with_a_company("visa").await?;
        w.bill_through_a_power_cut(if at % 2 == 0 { Cut::Before(at) } else { Cut::After(at) }).await?;
        w.rest().await?;
        ensure!(taken_from(&w, company).await? <= PART, "cut at {at}, the company paid twice");
        w.proven().await?;
    }
    Ok(())
}
