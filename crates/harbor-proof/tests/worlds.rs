//! Clubs in which anything happens in any order. `PROOF_SEED=<seed> PROOF_WORLDS=1` shows one again.

use std::time::Duration;

use anyhow::Result;
use harbor_proof::random::{Step, worlds};
use harbor_proof::world::World;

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

#[tokio::test]
async fn worlds_nobody_has_seen() -> Result<()> {
    let first = number("PROOF_SEED", 1_000);
    worlds(first..first + number("PROOF_WORLDS", 3), patience()).await
}
