//! Clubs in which anything happens in any order. `PROOF_SEED=<seed> PROOF_WORLDS=1` shows one again.

use std::time::Duration;

use anyhow::{Result, ensure};
use chrono::Datelike;
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::random::{Step, worlds};
use harbor_proof::world::{Member, PRICE, World};

fn number(name: &str, usual: u64) -> u64 {
    std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(usual)
}

/// How long one that breaks a rule is made shorter.
fn patience() -> Duration {
    Duration::from_secs(number("PROOF_PATIENCE", 90))
}

#[tokio::test]
async fn the_same_worlds_every_time() -> Result<()> {
    worlds(1..=3, patience()).await
}

/// A step about a debt asks for a charge in the last quiet night, and nobody hears it.
#[tokio::test]
async fn a_request_that_is_lost_in_the_last_night_is_asked_once_more() -> Result<()> {
    let steps = [Step::Days(6), Step::RequestGetsLost(3), Step::Refund(3, true)];
    World::live(&steps).await?;
    World::live(&[&steps[..], &[Step::CardRefuses(3)]].concat()).await
}

/// Every debit that is under way arrives.
async fn debits_arrive(w: &mut World) -> Result<()> {
    let under_way: Vec<_> = w.book().await?.charges.into_iter().filter(|c| c.state == State::Pending).map(|c| c.psp).collect();
    for payment in under_way {
        w.bank(Event::Settle { payment }).await?;
    }
    w.deliver().await.map(drop)
}

/// The provider accepts the club again and a person has said so. Everybody has paid every month once by the end of it, also
/// whoever was asked for in that night with nobody hearing the answer. Whoever a person had to look up is charged by the desk.
async fn each_month_is_paid_once(mut w: World) -> Result<()> {
    debits_arrive(&mut w).await?;
    // The last of them is the company.
    for n in 0..5 {
        let owes = w.owes(n).await?;
        if owes > 0 {
            w.charge(n, owes, None).await?.done()?;
        }
    }
    debits_arrive(&mut w).await?;
    for n in 0..5 {
        ensure!(w.owes(n).await? == 0, "the provider accepts the club again, and payer {n} still owes {}", w.owes(n).await?);
    }
    let months = i64::from(w.today()?.month() - 2);
    let taken: i64 = w.book().await?.charges.iter().filter(|c| c.state == State::Taken).map(|c| c.amount).sum();
    ensure!(taken == months * 4 * PRICE, "four memberships and {months} months, and the provider took {taken}");
    w.proven().await
}

/// The keys are refused when Harbor asks for a charge, and no answer arrives. By the time they are good again
/// it is too late to ask once more, so Harbor cannot know that nothing was taken. A day after it asked, a
/// person is told, and until they looked nothing else is taken.
#[tokio::test]
async fn a_charge_harbor_can_not_ask_about_any_more_waits_for_a_person() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::LoseAnswer; 3]).await?;
    w.bank(Event::KeysRefused(true)).await?;
    w.bill().await?;
    w.days(1).await?;
    w.bank(Event::KeysRefused(false)).await?;
    ensure!(w.is_open(w.payment(0).await?["id"].as_str().unwrap_or_default()).await?, "Harbor knows how it ended, so this story shows nothing");
    w.a_person_ends_the_others().await?;
    ensure!(w.book().await?.charges.is_empty(), "something was taken after all");
    w.proven().await
}

/// What the seed 3 came down to.
#[tokio::test]
async fn answers_lost_in_a_night_of_refused_keys() -> Result<()> {
    each_month_is_paid_once(World::lived(&[Step::AnswersGetLost(0), Step::KeysRefusedForANight]).await?).await
}

/// A charge was made and nobody wrote that down. Then the keys are refused, and no notice comes for days.
#[tokio::test]
async fn a_charge_is_forgotten_and_the_keys_are_refused() -> Result<()> {
    each_month_is_paid_once(World::lived(&[Step::ForgetsAndIsRefused(30, 13)]).await?).await
}

#[tokio::test]
async fn worlds_nobody_has_seen() -> Result<()> {
    let first = number("PROOF_SEED", 1_000);
    worlds(first..first + number("PROOF_WORLDS", 3), patience()).await
}
