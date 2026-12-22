//! Clubs in which anything happens in any order. `PROOF_SEED=<seed> PROOF_WORLDS=1` shows one again.

use std::time::Duration;

use anyhow::Result;
use harbor_proof::random::worlds;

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

#[tokio::test]
async fn worlds_nobody_has_seen() -> Result<()> {
    let first = number("PROOF_SEED", 1_000);
    worlds(first..first + number("PROOF_WORLDS", 3), patience()).await
}
