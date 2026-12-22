//! Stories of somebody who signs in. Money that goes back, a run and the provider's account need a
//! person who proved a moment ago who they are.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::Next;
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

/// Everything a key can be given for money. What it may not do with it, it may never do.
const ALL: [&str; 4] = ["billing.read", "billing.write", "billing.refund", "settings.manage"];

#[tokio::test]
async fn a_key_never_lets_a_run_go() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    let key = w.key(&ALL).await?;
    let run = w.preview_to_approve().await?;
    w.refused_to_a_key(&key, &w.press_on_run(&run, "approve").await?).await?;
    w.act_as(1, &run, json!({ "action": "approve" })).await?;
    w.refused_to_a_key(&key, &w.press_on_run(&run, "start").await?).await?;
    ensure!(w.book().await?.charges.is_empty(), "a key charged somebody");
    w.act(&run, json!({ "action": "start", "first": 1 })).await?;
    w.run_in(&run, &["paused"]).await?;
    w.quiet().await?;
    let before = w.book().await?.charges.len();
    w.refused_to_a_key(&key, &w.press_on_run(&run, "resume").await?).await?;
    ensure!(w.book().await?.charges.len() == before, "a key charged somebody");
    w.act(&run, json!({ "action": "resume" })).await?;
    w.finished(&run).await?;
    w.proven().await
}

#[tokio::test]
async fn a_key_never_changes_the_provider() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let key = w.key(&ALL).await?;
    w.refused_to_a_key(&key, &w.press_to_rename_provider("Front desk")).await?;
    ensure!(w.provider_name().await?.is_empty(), "a key changed the provider's account");
    w.bill().await?;
    w.proven().await
}

#[tokio::test]
async fn a_key_never_gives_up_on_a_debt() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    let key = w.key(&ALL).await?;
    w.next(0, vec![Next::Refuse("51".into())]).await?;
    w.bill().await?;
    let list = format!("/v1/billing/debts?club_id={}&limit=200", w.club);
    let debt = w.get(&list).await?["debts"][0]["id"].as_str().context("nobody is shown to owe anything")?.to_string();
    w.post(&format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "Asked at the desk" })).await?.done()?;
    let asked = w.get(&list).await?["debts"][0]["write_off"]["id"].as_str().context("nobody is shown to have asked")?.to_string();
    w.refused_to_a_key(&key, &Press::new(format!("/v1/billing/write-offs/{asked}"), json!({ "approve": true }))).await?;
    // The debt is still there, so it is tried again and paid.
    w.days(8).await?;
    w.proven().await
}

#[tokio::test]
async fn a_key_does_with_money_only_what_it_was_given() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    let path = format!("/v1/clubs/{}/billing", w.club);
    let version = w.get(&path).await?["settings"]["version"].as_i64().context("the settings have no version")?;
    w.limit_refunds(version, 5_000).await?;
    // Whoever could move the limit would have none.
    let all = w.key(&ALL).await?;
    w.refused_to_a_key(&all, &Press::changes(path.clone(), version + 1, json!({ "refund_limit_minor": 1_000_000 }))).await?;
    w.bill().await?;
    let payment = paid_by_first(&w).await?;
    let reads = w.key(&["billing.read"]).await?;
    w.refused_to_a_key(&reads, &Press::cash(w.account(0), PRICE)).await?;
    w.refused_to_a_key(&reads, &Press::part_of_a_refund(&payment, 4_000)).await?;
    let takes = w.key(&["billing.read", "billing.write"]).await?;
    w.refused_to_a_key(&takes, &Press::part_of_a_refund(&payment, 4_000)).await?;
    ensure!(w.book().await?.refunds.is_empty(), "a key that takes payments gave money back");
    let gives = w.key(&ALL).await?;
    ensure!(!w.press_with_key(&gives, &Press::refund(&payment)).await?.went()?, "a key gave back more than the limit");
    // The second one would be within the limit by itself, and is not together with the first.
    w.press_with_key(&gives, &Press::part_of_a_refund(&payment, 4_000)).await?.done()?;
    ensure!(!w.press_with_key(&gives, &Press::part_of_a_refund(&payment, 4_000)).await?.went()?, "a key went past the limit in two steps");
    w.days(1).await?;
    let back: i64 = w.book().await?.refunds.iter().map(|r| r.amount).sum();
    ensure!(back == 4_000, "{back} went back");
    // The limit is for keys. Somebody who just signed in gives back the rest.
    let who = w.sign_in().await?;
    w.press_twice(&who, &Press::refund(&payment)).await?;
    w.days(1).await?;
    let back: i64 = w.book().await?.refunds.iter().map(|r| r.amount).sum();
    ensure!(back == PRICE, "{back} went back in all");
    w.proven().await
}
