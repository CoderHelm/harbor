//! The answer to a charge or a refund was lost, and before Harbor asks again staff write something else
//! into the club's account at the provider: another merchant account, that of another company, or the other
//! environment. None of them knows what another was asked, so whoever asks there takes the money twice.

use anyhow::{Context, Result};
use harbor_proof::asks::Asks;
use harbor_proof::world::{Account, Member, World, causes_between};

/// What Harbor logs when it took a payment and has heard nothing from the provider for three days.
const NO_WORD: &str = "news that never came";

async fn is_asked_after_a_change(mut w: World, refund: bool, to: Account) -> Result<()> {
    let asks = Asks::next(&mut w, refund).await?;
    asks.answer_is_lost(&mut w).await?;
    w.changes_account(to).await?;
    // Harbor asks for 20 hours, and each time it has to ask where it asked first.
    for minutes in [11, 6 * 60, 6 * 60] {
        w.minutes(minutes)?;
        w.nightly().await?;
        asks.once(&w, "in the hours after the change").await?;
    }
    asks.press(&mut w).await?;
    asks.once(&w, "after staff pressed again at the new account").await?;
    w.nights_without_word(3).await?;
    asks.once(&w, "in the days after the change").await?;
    w.changes_account(Account::First).await?;
    asks.is_done_once(&mut w).await?;
    w.proven().await
}

async fn at_adyen(refund: bool, to: Account) -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    // With the others the account is another one afterwards, and it has taken nothing yet.
    if !refund && matches!(to, Account::OtherMerchant) {
        causes_between(NO_WORD, 1, 80)?;
        w.grumbles = &[NO_WORD];
    }
    is_asked_after_a_change(w, refund, to).await.with_context(|| format!("{to:?}"))
}

async fn at_stripe(refund: bool) -> Result<()> {
    if !refund {
        causes_between(NO_WORD, 1, 80)?;
    }
    for to in [Account::OtherCompany, Account::OtherEnvironment] {
        let mut w = World::open_with_stripe(vec![Member::card()]).await?;
        w.grumbles = if refund { &[] } else { &[NO_WORD] };
        is_asked_after_a_change(w, refund, to).await.with_context(|| format!("{to:?}"))?;
    }
    Ok(())
}

#[tokio::test]
async fn a_lost_charge_is_made_once_when_the_merchant_account_changes() -> Result<()> {
    at_adyen(false, Account::OtherMerchant).await
}

#[tokio::test]
async fn a_lost_charge_is_made_once_when_the_company_changes() -> Result<()> {
    at_adyen(false, Account::OtherCompany).await
}

#[tokio::test]
async fn a_lost_charge_is_made_once_when_the_environment_changes() -> Result<()> {
    at_adyen(false, Account::OtherEnvironment).await
}

#[tokio::test]
async fn a_lost_refund_is_made_once_when_the_merchant_account_changes() -> Result<()> {
    at_adyen(true, Account::OtherMerchant).await
}

#[tokio::test]
async fn a_lost_refund_is_made_once_when_the_company_changes() -> Result<()> {
    at_adyen(true, Account::OtherCompany).await
}

#[tokio::test]
async fn a_lost_refund_is_made_once_when_the_environment_changes() -> Result<()> {
    at_adyen(true, Account::OtherEnvironment).await
}

/// There the key alone says which account is meant.
#[tokio::test]
async fn a_lost_charge_is_made_once_when_the_key_changes_at_stripe() -> Result<()> {
    at_stripe(false).await
}

#[tokio::test]
async fn a_lost_refund_is_made_once_when_the_key_changes_at_stripe() -> Result<()> {
    at_stripe(true).await
}
