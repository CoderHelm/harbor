//! Clubs in which anything happens in any order. `PROOF_SEED=<seed> PROOF_WORLDS=1` shows one again.

use std::time::Duration;

use anyhow::{Result, ensure};
use harbor_proof::bank::{Event, Next};
use harbor_proof::random::{Step, worlds};
use harbor_proof::world::{Member, World};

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
    World::live(&[Step::AnswersGetLost(0), Step::KeysRefusedForANight]).await
}

/// A charge was made and nobody wrote that down. Then the keys are refused, and no notice comes for days.
#[tokio::test]
async fn a_charge_is_forgotten_and_the_keys_are_refused() -> Result<()> {
    World::live(&[Step::ForgetsAndIsRefused(30, 13)]).await
}

#[tokio::test]
async fn worlds_nobody_has_seen() -> Result<()> {
    let first = number("PROOF_SEED", 1_000);
    worlds(first..first + number("PROOF_WORLDS", 3), patience()).await
}
