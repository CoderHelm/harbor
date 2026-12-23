//! Stories of somebody who signs in. Money that goes back, a run and the provider's account need a
//! person who proved a moment ago who they are.

use anyhow::{Context, Result, ensure};
use chrono::Days;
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
const ALL: [&str; 3] = ["billing.read", "billing.write", "settings.manage"];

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
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    let list = format!("/v1/billing/debts?club_id={}&limit=200", w.club);
    let debt = w.get(&list).await?["debts"][0]["id"].as_str().context("nobody is shown to owe anything")?.to_string();
    w.at_the_desk(&format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "Asked at the desk" })).await?.done()?;
    let asked = w.get(&list).await?["debts"][0]["write_off"]["id"].as_str().context("nobody is shown to have asked")?.to_string();
    w.refused_to_a_key(&key, &Press::new(format!("/v1/billing/write-offs/{asked}"), json!({ "approve": true }))).await?;
    // The debt is still there, so it is tried again and paid.
    w.days(8).await?;
    w.proven().await
}

/// A program may write down cash, and nothing that takes money from somebody, gives it back or changes what is owed.
#[tokio::test]
async fn a_key_takes_nothing_and_gives_nothing_back() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    for never in ["billing.refund", "memberships.write"] {
        ensure!(w.key(&["billing.read", "billing.write", never]).await.is_err(), "a key was given {never}");
    }
    w.next(1, vec![Next::Refuse("12".into())]).await?;
    w.next(2, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    let key = w.key(&ALL).await?;
    let paid = paid_by_first(&w).await?;
    let bill = w.bill_of(&paid).await?;
    let owed = w.bill_for(1).await?;
    let (first, second) = (w.account(0).to_string(), w.account(1).to_string());
    let debts = w.get(&format!("/v1/billing/debts?club_id={}&limit=200", w.club)).await?;
    let debt = debts["debts"].as_array().and_then(|d| d.iter().find(|d| d["account_id"] == second.as_str())).context("the second owes nothing")?;
    let debt = debt["id"].as_str().context("the debt has no id")?.to_string();
    let card = w.get(&format!("/v1/billing/accounts/{second}")).await?["methods"][0]["id"].as_str().context("there is no card")?.to_string();
    let reader = w.add_reader("DESK-9").await?;
    let before = w.book().await?;
    let (why, mut went) = ("Asked at the desk", Vec::new());
    let (today, half) = (w.today()?, PRICE / 2);
    let parts = json!({ "parts": [{ "due_on": today, "amount_minor": half }, { "due_on": today + Days::new(14), "amount_minor": PRICE - half }] });
    let stored = |more: bool| json!({ "account_id": second, "amount_minor": PRICE, "how": "stored", "invoice_id": owed, "more_than_owed": more });
    for (path, body) in [
        ("/v1/payments".to_string(), stored(false)),
        ("/v1/payments".to_string(), stored(true)),
        (format!("/v1/billing/debts/{debt}/charge"), Value::Null),
        (format!("/v1/terminals/{reader}/payments"), json!({ "account_id": second, "amount_minor": PRICE, "invoice_id": null })),
        (format!("/v1/payments/{paid}/refunds"), json!({ "reason": why, "owes_less": false })),
        (format!("/v1/payments/{paid}/refunds"), json!({ "reason": why, "owes_less": false, "amount_minor": 1 })),
        (format!("/v1/invoices/{bill}/credit"), json!({ "reason": why })),
        (format!("/v1/invoices/{owed}/installments"), parts),
        (format!("/v1/billing/accounts/{first}/credit"), json!({ "amount_minor": PRICE, "reason": why })),
        (format!("/v1/billing/accounts/{first}/gift-card"), json!({ "code": "NONE" })),
        (format!("/v1/billing/methods/{card}"), json!({ "action": "remove" })),
        // Harbor charges these by itself, so a bill is as good as a charge.
        ("/v1/invoices".to_string(), json!({ "account_id": first, "lines": [{ "description": "Locker", "amount_minor": PRICE }] })),
        ("/v1/billing/gift-cards".to_string(), json!({ "account_id": first, "amount_minor": PRICE, "how": "bill" })),
    ] {
        if let Err(e) = w.refused_to_a_key(&key, &Press::new(path, body)).await {
            went.push(format!("{e:#}"));
        }
    }
    ensure!(went.is_empty(), "{}", went.join("\n"));
    let after = w.book().await?;
    ensure!(after.charges.len() == before.charges.len() && after.refunds.is_empty(), "a key moved money");
    ensure!(w.bill_for(1).await? == owed, "a key changed what somebody owes");
    // The members' cards still work, and a person does with one press what the key could not.
    w.at_the_desk(&format!("/v1/billing/debts/{debt}/charge"), Value::Null).await?.done()?;
    w.takes_cash_with(&key, 2, PRICE).await?;
    let who = w.sign_in().await?;
    w.press_twice(&who, &Press::refund(&paid)).await?;
    w.days(9).await?;
    ensure!(w.book().await?.refunds.len() == 1, "it went back another number of times than once");
    w.proven().await
}

/// What a key may never do is refused before anybody looks at what it sent. Otherwise a program is told how to do it, and
/// tries on. Only what is refused to every key stands here. A bill, cash and the start of a run depend on what is asked for.
#[tokio::test]
async fn a_key_is_refused_before_its_request_is_read() -> Result<()> {
    let w = World::open(vec![Member::card()]).await?;
    let key = w.key(&ALL).await?;
    let (id, club) = (uuid::Uuid::new_v4(), &w.club);
    let mut went = Vec::new();
    for path in [
        format!("/v1/payments/{id}/refunds"),
        format!("/v1/payments/{id}/let-go"),
        format!("/v1/payments/{id}/found"),
        format!("/v1/terminals/{id}/payments"),
        format!("/v1/invoices/{id}/credit"),
        format!("/v1/invoices/{id}/installments"),
        format!("/v1/billing/accounts/{id}/credit"),
        format!("/v1/billing/accounts/{id}/gift-card"),
        format!("/v1/billing/methods/{id}"),
        format!("/v1/billing/credits/{id}"),
        format!("/v1/billing/failures/{id}"),
        format!("/v1/billing/write-offs/{id}"),
        "/v1/billing/splits".to_string(),
        format!("/v1/billing/splits/{id}"),
        format!("/v1/billing/splits/{id}/end"),
        format!("/v1/bookings/{id}/bill-fee"),
        format!("/v1/bookings/{id}/waive-fee"),
        format!("/v1/clubs/{club}/billing"),
        format!("/v1/old-payments/{id}/what-for"),
        format!("/v1/switch-exceptions/{id}/settle"),
        format!("/v1/people/{id}/merge"),
        format!("/v1/price-increases/{id}/members"),
    ] {
        if let Err(e) = w.refused_to_a_key(&key, &Press::new(path, json!("nothing it knows"))).await {
            went.push(format!("{e:#}"));
        }
    }
    for path in [format!("/v1/billing/accounts/{id}"), format!("/v1/clubs/{club}/billing"), format!("/v1/company-agreements/{id}")] {
        if let Err(e) = w.refused_to_a_key(&key, &Press::changes(path, 1, json!("nothing it knows"))).await {
            went.push(format!("{e:#}"));
        }
    }
    ensure!(went.is_empty(), "{} of 25 were read before the key was refused:\n{}", went.len(), went.join("\n"));
    w.proven().await
}

/// The club says how much somebody gives back without the permission for more. Two steps do not go past it.
#[tokio::test]
async fn a_colleague_gives_back_no_more_than_the_club_lets_them() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    let path = format!("/v1/clubs/{}/billing", w.club);
    let version = w.get(&path).await?["settings"]["version"].as_i64().context("the settings have no version")?;
    w.limit_refunds(version, 5_000).await?;
    w.bill().await?;
    let payment = paid_by_first(&w).await?;
    let desk = w.a_colleague_who_may(&["billing.read", "billing.write", "people.read"]).await?;
    ensure!(!w.press(&desk, &Press::refund(&payment)).await?.went()?, "a colleague gave back more than the limit");
    w.press_twice(&desk, &Press::part_of_a_refund(&payment, 4_000)).await?;
    ensure!(!w.press(&desk, &Press::part_of_a_refund(&payment, 4_000)).await?.went()?, "a colleague went past the limit in two steps");
    w.days(1).await?;
    let back = |book: &[harbor_proof::bank::Refund]| book.iter().map(|r| r.amount).sum::<i64>();
    let now = back(&w.book().await?.refunds);
    ensure!(now == 4_000, "{now} went back");
    // Somebody who may give back more gives back the rest.
    let who = w.sign_in().await?;
    w.press_twice(&who, &Press::refund(&payment)).await?;
    w.days(1).await?;
    let now = back(&w.book().await?.refunds);
    ensure!(now == PRICE, "{now} went back in all");
    w.proven().await
}
