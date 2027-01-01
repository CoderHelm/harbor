//! Stories of two clubs that share one server and do not know each other. What goes wrong with the
//! bills of one is no reason for the other to wait.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use harbor_proof::stopped::Saving;
use harbor_proof::world::{Member, PRICE, World, causes, causes_between};
use serde_json::json;

const NOBODY: [i64; 3] = [0; 3];
const EACH_ONCE: [i64; 3] = [1; 3];

/// The server looks after the first of them first.
async fn two_teams() -> Result<(World, World)> {
    let members = vec![Member::with_nothing().who_paid_before(); 3];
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
    causes_between("Somebody is working on this right now", 3, 12)?;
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
    // Longer than Harbor waits for something that somebody else holds, so it gives each of the three up at least once.
    tokio::time::sleep(Duration::from_secs(12)).await;

    held.pop().context("nobody is held up")?.let_go().await?;
    stuck.is_taken_up_again(&runs[0]).await?;
    stuck.finished(&runs[0]).await?;
    both_paid_once([stuck, other]).await
}

/// One payer of the first team can never be billed, and its run is tried until it waits for somebody.
#[tokio::test]
async fn one_team_fails_again_and_again_and_the_other_sends_its_bills() -> Result<()> {
    causes("this story refuses it", 6)?;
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

/// What a payer opens and what staff look up about the old system go by the team's own address, and
/// nothing of it can be reached by way of the other's.
#[tokio::test]
async fn links_and_old_payments_are_only_at_the_address_of_their_own_team() -> Result<()> {
    let (mut one, mut other) = two_teams().await?;
    let link = one.link_for_a_card(0).await?;
    let (address, secret) = link.split_once('#').context("the link has no secret")?;
    assert_eq!(address, format!("http://{}/pay", one.host()), "the link leads somewhere else");
    let read = one.payer_sends("read", json!({ "secret": secret })).await?.done()?;
    assert_eq!((&read["what"], &read["state"], read["words"]["version"].is_string()), (&json!("store"), &json!("new"), true), "{read}");
    // Neither team has connected a provider, and the payer has to be told so.
    let opened = one.payer_sends("open", json!({ "secret": secret, "agreed": read["words"]["version"] })).await?;
    assert_eq!(opened.status, 409, "{}", opened.body);
    let there = other.payer_sends("read", json!({ "secret": secret })).await?;
    assert_eq!(there.status, 404, "the other team knows a link that is not its own: {}", there.body);

    let old = one.old_payments(0).await?;
    assert_eq!((old.len(), &old[0]["amount_minor"], &old[0]["payment_ref"]), (1, &json!(PRICE), &json!("FEBRUARY0")), "{old:?}");
    let id = old[0]["id"].as_str().context("the old payment has no id")?;
    // It was over before Harbor began, so nobody has to say what it was for.
    let said = one.was_for_something_else(id).await?;
    assert_eq!(said.status, 409, "{}", said.body);
    let said = other.was_for_something_else(id).await?;
    assert_eq!(said.status, 404, "the other team knows a payment that is not its own: {}", said.body);

    one.bill().await?;
    assert_eq!(other.bills_sent().await?, NOBODY, "the other team was billed as well");
    other.bill().await?;
    both_paid_once([one, other]).await
}
