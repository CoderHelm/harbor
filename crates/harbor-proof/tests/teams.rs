//! Stories of two clubs that share one server and do not know each other. What goes wrong with the
//! bills of one is no reason for the other to wait.

use anyhow::{Context, Result, ensure};
use harbor_proof::stopped::Saving;
use harbor_proof::world::{Member, PRICE, World};
use serde_json::json;

const NOBODY: [i64; 3] = [0; 3];
const EACH_ONCE: [i64; 3] = [1; 3];

/// The server looks after the first of them first.
async fn two_teams() -> Result<(World, World)> {
    let members = vec![Member::with_nothing(); 3];
    let teams = World::open_as_teams(vec![("tidewater", members.clone()), ("quayside", members)]).await?;
    <[World; 2]>::try_from(teams).ok().map(|[first, second]| (first, second)).context("there are not two teams")
}

/// Everybody of both teams has one bill, pays it at the desk, and is never sent another.
async fn both_paid_once(mut teams: [World; 2]) -> Result<()> {
    for w in &mut teams {
        assert_eq!(w.bills_sent().await?, EACH_ONCE, "how many bills each member has");
        w.holds().await?;
        for n in 0..3 {
            ensure!(w.cash(n, PRICE).await?, "the desk could not take what they owe");
        }
    }
    for mut w in teams {
        w.bill().await?;
        w.rest().await?;
        assert_eq!(w.bills_sent().await?, EACH_ONCE, "how many bills each member has after some days");
        w.proven().await?;
    }
    Ok(())
}

#[tokio::test]
async fn one_team_is_stuck_and_the_other_sends_its_bills() -> Result<()> {
    let (mut stuck, mut other) = two_teams().await?;
    let run = stuck.preview().await?;
    let held = stuck.hold(Saving::Bill).await?;
    stuck.act(&run, json!({ "action": "start" })).await?;
    stuck.who_waits(Saving::Bill).await?;

    other.bill().await.context("the other team bills its month")?;
    assert_eq!(other.bills_sent().await?, EACH_ONCE, "the other team's bills");
    assert_eq!(stuck.bills_sent().await?, NOBODY, "the first team was not stuck, so this story shows nothing");

    held.let_go().await?;
    stuck.is_taken_up_again(&run).await?;
    stuck.finished(&run).await?;
    both_paid_once([stuck, other]).await
}

/// The power goes while both are at it. The server takes up both, and the first is still stuck.
#[tokio::test]
async fn one_team_is_stuck_when_the_server_takes_up_the_runs_of_both() -> Result<()> {
    let (mut stuck, mut other) = two_teams().await?;
    let mut runs = Vec::new();
    let mut held = Vec::new();
    for w in [&mut stuck, &mut other] {
        runs.push(w.preview().await?);
        held.push(w.hold(Saving::Bill).await?);
    }
    for (w, run) in [&stuck, &other].into_iter().zip(&runs) {
        w.act(run, json!({ "action": "start" })).await?;
        w.who_waits(Saving::Bill).await?;
    }
    other.power_cut().await?;
    held.pop().context("nobody is held up")?.let_go().await?;
    other.start().await?;

    // Nobody presses anything.
    other.finished(&runs[1]).await.context("the other team's run is taken up")?;
    assert_eq!(other.bills_sent().await?, EACH_ONCE, "the other team's bills");
    assert_eq!(stuck.bills_sent().await?, NOBODY, "the first team was not stuck, so this story shows nothing");

    held.pop().context("nobody is held up")?.let_go().await?;
    stuck.is_taken_up_again(&runs[0]).await?;
    stuck.finished(&runs[0]).await?;
    both_paid_once([stuck, other]).await
}

/// One payer of the first team can never be billed, and its run is tried until it waits for somebody.
#[tokio::test]
async fn one_team_fails_again_and_again_and_the_other_sends_its_bills() -> Result<()> {
    let (mut failing, mut other) = two_teams().await?;
    let run = failing.preview().await?;
    failing.refuses(Saving::Bill, 1).await?;
    failing.act(&run, json!({ "action": "start" })).await?;
    other.bill().await.context("the other team bills its month")?;
    assert_eq!(other.bills_sent().await?, EACH_ONCE, "the other team's bills");

    failing.gives_up(&run).await?;
    assert_eq!(failing.bills_sent().await?, [1, 0, 1], "everybody else of the first team has a bill");
    assert_eq!(other.bills_sent().await?, EACH_ONCE, "the other team's bills after every try of the first");
    failing.act(&run, json!({ "action": "resume" })).await?;
    failing.finished(&run).await?;
    failing.refuses_nothing().await?;
    failing.bill().await?;
    both_paid_once([failing, other]).await
}
