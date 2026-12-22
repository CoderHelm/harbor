//! Stories of somebody who signs in. Money that goes back, a run and the provider's account need a
//! person who proved a moment ago who they are.

use anyhow::{Result, ensure};
use harbor_proof::person::Press;
use harbor_proof::world::{Member, PRICE, World};
use serde_json::{Value, json};

/// Longer than a sign in counts for these, and shorter than Harbor waits before it locks the screen.
const TOO_LONG: i64 = 11;

async fn paid_by_first(w: &World) -> Result<String> {
    Ok(w.payment(0).await?["id"].as_str().unwrap_or_default().to_string())
}

#[tokio::test]
async fn a_refund_needs_somebody_who_just_signed_in() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    w.bill().await?;
    let refund = Press::refund(&paid_by_first(&w).await?);
    let who = w.sign_in().await?;
    ensure!(!w.press_from_another_site(&who, &refund).await?.went()?, "another site gave money back in their name");
    w.minutes(TOO_LONG)?;
    w.has_to_prove_again(&who, &refund).await?;
    ensure!(w.book().await?.refunds.is_empty(), "money went back although it was refused");
    let who = w.sign_in().await?;
    w.press_twice(&who, &refund).await?;
    w.days(1).await?;
    ensure!(w.book().await?.refunds.len() == 1, "it went back another number of times than once");
    w.proven().await
}

#[tokio::test]
async fn a_run_needs_somebody_who_just_signed_in() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    let run = w.preview_to_approve().await?;
    let who = w.sign_in().await?;
    w.minutes(TOO_LONG)?;
    let approve = w.press_on_run(&run, "approve").await?;
    w.has_to_prove_again(&who, &approve).await?;
    let who = w.sign_in().await?;
    w.press_twice(&who, &approve).await?;
    w.minutes(TOO_LONG)?;
    let start = w.press_on_run(&run, "start").await?;
    w.has_to_prove_again(&who, &start).await?;
    ensure!(w.book().await?.charges.is_empty(), "somebody was charged although it was refused");
    let who = w.sign_in().await?;
    w.press_twice(&who, &start).await?;
    w.finished(&run).await?;
    ensure!(w.book().await?.charges.len() == 2, "the two were not charged once each");
    w.proven().await
}

#[tokio::test]
async fn another_provider_account_needs_somebody_who_just_signed_in() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let who = w.sign_in().await?;
    let rename = w.press_to_rename_provider("Front desk");
    w.minutes(TOO_LONG)?;
    w.has_to_prove_again(&who, &rename).await?;
    ensure!(w.provider_name().await?.is_empty(), "it was changed although it was refused");
    let who = w.sign_in().await?;
    w.press_twice(&who, &rename).await?;
    ensure!(w.provider_name().await? == "Front desk", "it was not changed");
    w.bill().await?;
    w.proven().await
}

async fn needs_a_key(w: &World, path: &str, body: Value) -> Result<()> {
    let said = w.post_without_key(path, body).await?;
    ensure!(said.status == 400 && said.body["type"] == "key_needed", "{} was answered {}: {}", said.to, said.status, said.body);
    Ok(())
}

#[tokio::test]
async fn nothing_moves_money_without_the_key_of_one_press() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    let run = w.preview().await?;
    let start = json!({ "action": "start" });
    needs_a_key(&w, &format!("/v1/billing/runs/{run}"), start.clone()).await?;
    ensure!(w.book().await?.charges.is_empty(), "somebody was charged without a key");
    w.act(&run, start).await?;
    w.finished(&run).await?;
    let payment = paid_by_first(&w).await?;
    let invoice = w.bill_of(&payment).await?;
    let account = w.account(0).to_string();
    let before = w.book().await?;
    let nobody = "00000000-0000-4000-8000-000000000000";
    for (path, body) in [
        ("/v1/payments".to_string(), json!({ "account_id": account, "amount_minor": PRICE, "how": "stored" })),
        ("/v1/payments".to_string(), json!({ "account_id": account, "amount_minor": PRICE, "how": "cash" })),
        (format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Asked at the desk" })),
        (format!("/v1/invoices/{invoice}/credit"), json!({ "reason": "Asked at the desk" })),
        (format!("/v1/invoices/{invoice}/installments"), json!({})),
        (format!("/v1/billing/accounts/{account}/credit"), json!({ "amount_minor": PRICE, "reason": "Asked at the desk" })),
        (format!("/v1/billing/accounts/{account}/gift-card"), json!({ "code": "NONE" })),
        ("/v1/billing/gift-cards".to_string(), json!({ "amount_minor": PRICE })),
        (format!("/v1/billing/debts/{nobody}/charge"), json!({})),
        (format!("/v1/billing/debts/{nobody}/write-off"), json!({ "reason": "Asked at the desk" })),
        (format!("/v1/billing/credits/{nobody}"), json!({ "action": "approve" })),
    ] {
        needs_a_key(&w, &path, body).await?;
    }
    let after = w.book().await?;
    ensure!(before.charges.len() == after.charges.len() && after.refunds.is_empty(), "money moved without a key");
    w.proven().await
}
