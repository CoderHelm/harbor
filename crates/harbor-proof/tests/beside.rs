//! Stories of a club that has two systems for a while. For every payer and month one of them has
//! charged, or somebody is shown who and how much.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Next, State};
use harbor_proof::beside::Stop;
use harbor_proof::relay::Cut;
use harbor_proof::stopped::Saving;
use harbor_proof::world::{Member, PRICE, World, causes};
use serde_json::json;

fn members(n: usize) -> Vec<Member> {
    vec![Member::card(); n]
}

#[tokio::test]
async fn the_old_system_charges_and_harbor_only_follows() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.harbor_tries_to_charge(0).await?;
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.deliver().await?;
    w.follow().await?;
    w.harbor_tries_to_charge(1).await?;
    w.proven().await
}

#[tokio::test]
async fn a_few_payers_change_hands_and_then_the_club() -> Result<()> {
    let mut w = World::open_beside(members(3)).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.follow().await?;
    w.harbor_tries_to_charge(1).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-05-02", true).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.proven().await
}

#[tokio::test]
async fn some_are_given_back_after_harbor_billed_them() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.harbor_run().await?;
    w.old_run().await?;
    w.deliver().await?;
    w.give_back().await?;
    w.old_run().await?;
    w.follow().await?;
    w.until("2031-05-02", true).await?;
    w.old_run().await?;
    w.follow().await?;
    w.harbor_tries_to_charge(0).await?;
    w.proven().await
}

/// A run has seen that it may bill or charge a payer, and the club goes back before that is saved.
/// Nobody is charged from then on, and the run does not stay as it was for ever.
#[tokio::test]
async fn the_club_goes_back_between_the_question_and_the_charge() -> Result<()> {
    causes("Somebody is working on this right now", 1)?;
    for saving in [Saving::Charge, Saving::Bill] {
        let mut w = World::open_beside(members(3)).await?;
        w.hand_over(None, Stop::Really).await?;
        w.until("2031-04-02", true).await?;
        let run = w.approved_preview().await?;
        let before = w.times_taken().await?;
        let held = w.hold(saving).await?;
        ensure!(w.starts(&run).await?, "the run did not begin");
        w.who_waits(saving).await?;
        let back = w.goes_back_meanwhile(held).await?;
        // While a bill is being saved Harbor may ask them to wait, and then the run is as any other.
        ensure!(back || matches!(saving, Saving::Bill), "going back was refused although no charge was on its way");
        w.is_taken_up_again(&run).await.with_context(|| format!("they went back while Harbor saved a {saving:?}"))?;
        w.finished_without_word(&run).await?;
        if back {
            assert_eq!(w.times_taken().await?, before, "Harbor charged somebody after the club went back");
            w.they_went_back().await?;
            w.old_run().await?;
            w.follow().await?;
        }
        w.deliver().await?;
        w.days(2).await?;
        w.proven().await?;
    }
    Ok(())
}

#[tokio::test]
async fn notices_come_a_month_late_and_twice() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.notices_come(2);
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.until("2031-04-02", false).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-05-02", false).await?;
    w.harbor_run().await?;
    w.proven().await
}

/// The files Harbor has are from before the old system's run, so only its report says who paid.
#[tokio::test]
async fn the_old_system_ran_after_its_last_files() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.hand_over(None, Stop::Really).await?;
    w.harbor_run().await?;
    w.proven().await
}

#[tokio::test]
async fn nobody_billed_the_month_before_the_club_changed_hands() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.until("2031-04-02", true).await?;
    let from = w.now()?;
    w.hand_over(None, Stop::Really).await?;
    w.harbor_run().await?;
    for n in 0..2 {
        let taken = w.ended_since(n, from).await?;
        ensure!(taken == [(State::Taken, PRICE)], "nobody billed April, and Harbor was to charge Ada{n} for all of it: {taken:?}");
    }
    w.proven().await
}

#[tokio::test]
async fn a_debt_changes_hands_with_its_payer() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.until("2031-04-02", true).await?;
    w.next(1, vec![Next::Refuse("12".into())]).await?;
    w.old_run().await?;
    w.follow().await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-05-02", true).await?;
    w.harbor_run().await?;
    w.proven().await
}

#[tokio::test]
async fn somebody_there_presses_the_button_before_harbor_bills() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.old_staff_press(0).await?;
    w.deliver().await?;
    w.harbor_run().await?;
    w.proven().await
}

/// Both payments stand, so a person has to see it on the same day.
#[tokio::test]
async fn somebody_there_presses_the_button_after_harbor_billed() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.harbor_run().await?;
    w.old_staff_press(0).await?;
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn both_charge_at_the_same_moment() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    let run = w.approved_preview().await?;
    let month = w.next_there(0)?;
    let (there, here) = tokio::join!(w.old_asks(0, month), w.act(&run, json!({ "action": "start", "first": 1 })));
    here?;
    w.old_books(0, there?)?;
    w.go_on(&run).await?;
    w.proven().await
}

#[tokio::test]
async fn somebody_said_it_was_off_and_it_was_not() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.hand_over(None, Stop::Forgotten).await?;
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.deliver().await?;
    w.harbor_run().await?;
    w.proven().await
}

/// The files Harbor was given can be from before the old system stopped, and then nobody knows whom it still charged. So a
/// person says first that it stopped, and brings files that were made after that. Until then Harbor charges nobody.
#[tokio::test]
async fn nobody_confirms_with_files_from_before_the_old_system_stopped() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    let turn = w.switch(None).await?;
    let early = w.database_time().await?;
    w.follow().await?;
    w.confirms_too_early(&turn, early, "Say first that your current system bills none of them any more").await?;
    w.minutes(2)?;
    w.all_are_off_there(&turn).await?;
    w.confirms_too_early(&turn, early, "before billing stopped there").await?;
    // They come after it, and were made before it.
    w.follow().await?;
    w.confirms_too_early(&turn, early, "before billing stopped there").await?;
    w.until("2031-04-02", true).await?;
    w.confirms_too_early(&turn, early, "").await?;
    w.hand_over(None, Stop::Really).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.proven().await
}

/// Nobody can hand anybody over before the cards are looked up, so a power cut must not leave that undone.
#[tokio::test]
async fn cards_are_looked_up_in_the_end_when_the_power_was_cut() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.cards_are_looked_up_through_a_power_cut().await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.proven().await
}

/// How many places of a handover the power is cut at. The nightly job asks for all of them.
fn places() -> u64 {
    std::env::var("PROOF_PLACES").ok().and_then(|p| p.parse().ok()).unwrap_or(12)
}

#[tokio::test]
async fn a_handover_goes_on_after_the_power_was_cut_anywhere() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    let all = w.statements_to_hand_over(Some(&[0])).await?;
    w.proven().await?;
    let step = (all / places()).max(1);
    let (mut cut_off, mut tried) = (0, 0);
    for at in (1..=all).step_by(usize::try_from(step)?) {
        // Before and after take turns, since most of these statements only read.
        let cut = if tried % 2 == 0 { Cut::After(at) } else { Cut::Before(at) };
        tried += 1;
        let story = async {
            let mut w = World::open_beside(members(2)).await?;
            let off = w.hand_over_through_a_power_cut(Some(&[0]), cut).await?;
            w.until("2031-04-02", true).await?;
            w.old_run().await?;
            w.harbor_run().await?;
            w.proven().await?;
            anyhow::Ok(off)
        };
        cut_off += u64::from(story.await.with_context(|| format!("the power was cut {cut:?} of {all}"))?);
    }
    ensure!(cut_off * 10 >= tried * 8, "the power went only {cut_off} times of {tried}");
    Ok(())
}

#[tokio::test]
async fn a_key_never_changes_who_charges() -> Result<()> {
    let mut w = World::open_beside(members(2)).await?;
    w.a_key_may_not_switch(0, None).await?;
    let turn = w.switch(Some(&[0])).await?;
    w.a_key_may_not_switch(0, Some(&turn)).await?;
    w.hand_over(Some(&[0]), Stop::Really).await?;
    w.a_key_may_not_switch(0, Some(&turn)).await?;
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.proven().await
}
