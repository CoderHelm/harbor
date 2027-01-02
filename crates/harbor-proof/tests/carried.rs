//! Longer work that somebody asked for once is done once, also when Harbor stops in the middle of it.

use anyhow::{Result, ensure};
use harbor_proof::world::{Member, World};

async fn four_members() -> Result<World> {
    World::open(vec![Member::card(), Member::card(), Member::card(), Member::card()]).await
}

/// One has the new price when the power goes, and three do not. Both servers begin again in the same moment.
#[tokio::test]
async fn everybody_is_raised_once_when_the_power_was_cut_in_the_middle() -> Result<()> {
    let mut w = four_members().await?;
    let way = w.stands_at_the_second_member().await?;
    let increase = w.raises_everybody().await?;
    w.is_in_the_middle_of(&increase).await?;
    w.is_cut_off_there().await?;
    way.goes().await?;
    w.start().await?;
    ensure!(w.long_work_ends(&format!("/v1/price-increases/{increase}")).await?["refused"] == 0, "somebody was not raised");
    w.each_was_raised_once(&increase).await?;
    w.is_left_alone_for_a_while().await?;
    w.each_was_raised_once(&increase).await?;
    w.proven().await
}

/// It takes longer than anybody waits, and somebody is still at it. The other server leaves it alone.
#[tokio::test]
async fn an_increase_that_takes_long_is_not_begun_a_second_time() -> Result<()> {
    let w = four_members().await?;
    let way = w.stands_at_the_second_member().await?;
    let increase = w.raises_everybody().await?;
    for _ in 0..2 {
        ensure!(w.who_is_held_up().await?.len() == 1, "two are at the same increase");
        w.is_left_alone_for_a_while().await?;
        let now = w.increase(&increase).await?;
        ensure!(now["done"] == 1, "whoever is at it waits at the second member, and somebody else went on: {now}");
        ensure!(now["stands_still"].is_null(), "somebody is at it, and it is said to stand still: {now}");
    }
    way.goes().await?;
    w.long_work_ends(&format!("/v1/price-increases/{increase}")).await?;
    w.each_was_raised_once(&increase).await?;
    w.proven().await
}

/// Three times it was begun and never came to its end. Then it waits for a person, and a program cannot go on with it.
#[tokio::test]
async fn an_increase_waits_for_a_person_when_the_power_was_cut_three_times() -> Result<()> {
    let mut w = four_members().await?;
    let way = w.stands_at_the_second_member().await?;
    let increase = w.raises_everybody().await?;
    for _ in 0..2 {
        w.is_cut_off_there().await?;
        w.start().await?;
        w.who_is_held_up().await?;
        let who = w.sign_in().await?;
        let early = w.press(&who, &w.goes_on_with(&increase).await?).await?;
        ensure!(early.status == 409, "somebody went on with what Harbor is still at: {} {}", early.status, early.body);
    }
    w.is_cut_off_there().await?;
    w.start().await?;
    w.long_work_stands_still(&increase).await?;
    way.goes().await?;
    let press = w.goes_on_with(&increase).await?;
    let key = w.key(&["memberships.read", "billing.read", "billing.write"]).await?;
    w.refused_to_a_key(&key, &press).await?;
    let who = w.sign_in().await?;
    w.press(&who, &press).await?.done()?;
    w.long_work_ends(&format!("/v1/price-increases/{increase}")).await?;
    w.each_was_raised_once(&increase).await?;
    w.proven().await
}

#[tokio::test]
async fn a_copy_of_everything_is_finished_when_the_power_was_cut_in_the_middle() -> Result<()> {
    let mut w = four_members().await?;
    let way = w.stands_at_the_notes().await?;
    let copy = w.asks_for_a_copy().await?;
    w.is_cut_off_there().await?;
    way.goes().await?;
    w.start().await?;
    let done = w.long_work_ends(&format!("/v1/exports/{copy}")).await?;
    ensure!(done["url"].is_string() && done["rows"].as_i64() > Some(0) && done["reason"].is_null(), "the copy is done, and nobody can have it: {done}");
    w.proven().await
}
