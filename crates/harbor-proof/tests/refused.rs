//! The provider refuses to be asked: the key of a club, which is a fault of the club, or one charge, for a reason that
//! nobody knows. Neither says anything about a payer.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Event, Next};
use harbor_proof::places::{Club, Month, Places};
use harbor_proof::world::{Member, PRICE, World, causes};
use serde_json::json;

/// Harbor sounds this alarm every night while the provider refuses the key of a club.
const ALARM: &str = "charging_refused";

/// The key of one club is wrong. The two others bill as if it were not there. The third is told, and its members are
/// not: for five nights nobody of them is a debtor, is written to or is kept out. Once the key is right, each of its
/// months is taken once.
#[tokio::test]
async fn a_club_that_cannot_charge_stops_no_other() -> Result<()> {
    let more = vec![Month::new(0, 1, "USD", 4_900), Month::new(1, 1, "USD", 4_900), Month::new(0, 2, "USD", 5_900), Month::new(2, 2, "USD", 5_900)];
    let mut p = Places::open(3, &[Club::new("Tidewater South", "USD"), Club::new("Tidewater East", "USD").with_a_wrong_key()], more).await?;
    let runs = [p.preview(2).await?, p.preview(0).await?, p.preview(1).await?];
    p.goes_on(&runs[0]).await?;
    p.all_start(&runs[1..]).await?;
    p.finish(&runs[1..]).await?;
    causes(ALARM, 5)?;
    p.w.grumbles = &[ALARM];
    p.w.days(5).await?;
    p.w.grumbles = &[];
    p.each_was_taken_once(&[0, 1]).await?;
    p.no_member_hears_of_it(2).await?;
    let stopped = &p.runs(&runs[..1]).await?[0];
    ensure!(stopped["state"] != "done", "the run of a club without a key says it is done: {stopped}");

    p.key_is_right().await?;
    let who = p.w.sign_in().await?;
    p.works_again(&who, 2, &runs[..1]).await?.done()?;
    p.w.days(1).await?;
    p.finish(&runs[..1]).await?;
    p.proven(&[0, 1, 2]).await
}

/// Three clubs have the same wrong key, and staff stopped the run of one of them as well, before anybody knew. A person who
/// says that the key works lets the two others go on in the same step. The third waits until somebody lets it go on.
#[tokio::test]
async fn a_run_that_staff_stopped_does_not_go_on_with_the_others() -> Result<()> {
    let wrong = |name| Club::new(name, "USD").with_a_wrong_key();
    let more = vec![Month::new(0, 1, "USD", 4_900), Month::new(1, 2, "USD", 5_900), Month::new(2, 3, "USD", 6_900)];
    let mut p = Places::open(3, &[wrong("Tidewater South"), wrong("Tidewater East"), wrong("Tidewater West")], more).await?;
    let runs = [p.preview(1).await?, p.preview(2).await?, p.preview(3).await?];
    p.requests_wait(true).await?;
    p.all_start(&runs).await?;
    p.until_each_was_sent().await?;
    p.w.act(&runs[2], json!({ "action": "pause" })).await?;
    p.requests_wait(false).await?;
    for run in &runs {
        p.w.run_in(run, &["paused"]).await?;
    }
    causes(ALARM, 2)?;
    p.w.grumbles = &[ALARM];
    p.w.days(2).await?;
    p.w.grumbles = &[];
    p.each_was_taken_once(&[]).await?;
    for club in 1..4 {
        p.no_member_hears_of_it(club).await?;
    }

    p.key_is_right().await?;
    let who = p.w.sign_in().await?;
    p.only_these_go_on(1, &runs[..2], 10_800).await?;
    let key = p.w.key(&["billing.write"]).await?;
    p.no_key_says_that_it_works(&key, 1, &runs[..2]).await?;
    let all = p.works_again(&who, 1, &runs).await?;
    ensure!(all.status == 409, "a run that staff had stopped was to go on with the others: {} {}", all.status, all.body);
    p.only_these_go_on(1, &runs[..2], 10_800).await?;
    p.works_again(&who, 1, &runs[..2]).await?.done()?;
    p.finish(&runs[..2]).await?;
    for run in &runs[..2] {
        ensure!(p.times_resumed(run).await? == 1, "the run {run} has to have one line in Activity that it went on");
    }
    p.w.days(1).await?;
    p.each_was_taken_once(&[1, 2]).await?;
    ensure!(p.runs(&runs[2..]).await?[0]["state"] == "paused", "the run that staff had stopped went on by itself");

    p.goes_on(&runs[2]).await?;
    p.finish(&runs[2..]).await?;
    p.proven(&[1, 2, 3]).await
}

/// One of three is turned down for a reason nobody knows, and no bank was asked. They owe the bill, are no debtor for it, and
/// wait on the list until a person decides.
async fn one_was_not_tried(code: &str) -> Result<(World, String)> {
    let mut w = World::open(vec![Member::card(), Member::card(), Member::card()]).await?;
    w.next(1, vec![Next::TurnDown(code.into())]).await?;
    w.bill().await?;
    for _ in 0..5 {
        let to_decide = w.to_decide(1).await?;
        ensure!(to_decide.len() == 1 && to_decide[0]["kind"] == "refused", "the charge that was not tried is not on the list: {to_decide:?}");
        ensure!(w.owes(1).await? == PRICE && w.has_no_debt(1).await?, "nobody asked their bank, and they are a debtor for it");
        ensure!(w.times_taken().await? == 2, "the two others were not taken once, or this one was taken without a person");
        w.days(1).await?;
    }
    w.holds().await?;
    let payment = w.to_decide(1).await?[0]["payment_id"].as_str().unwrap_or_default().to_string();
    Ok((w, payment))
}

#[tokio::test]
async fn a_charge_that_was_not_tried_is_made_once_when_a_person_says_so() -> Result<()> {
    // The second is a kind of card that is not switched on.
    for code in ["905_3", "905_1"] {
        is_made_once_when_a_person_says_so(code).await.with_context(|| format!("turned down with {code}"))?;
    }
    Ok(())
}

async fn is_made_once_when_a_person_says_so(code: &str) -> Result<()> {
    let (mut w, payment) = one_was_not_tried(code).await?;
    let again = json!({ "action": "again", "reason": "The provider was asked" });
    let path = format!("/v1/billing/failures/{payment}");
    w.at_the_desk(&path, again.clone()).await?.done()?;
    let twice = w.at_the_desk(&path, again).await?;
    ensure!(twice.status == 409, "the same charge was let go twice: {} {}", twice.status, twice.body);
    w.deliver().await?;
    ensure!(w.times_taken().await? == 3 && w.owes(1).await? == 0, "it was to be taken once");
    ensure!(w.has_no_debt(1).await? && w.to_decide(1).await?.is_empty(), "it is paid, and a list still has it");
    w.rest().await?;
    w.proven().await
}

#[tokio::test]
async fn a_charge_that_was_not_tried_is_a_debt_from_the_day_a_person_says_so() -> Result<()> {
    let (mut w, payment) = one_was_not_tried("905_3").await?;
    let today = w.today()?;
    let other = json!({ "action": "ask_for_card", "reason": "They bring another card" });
    w.at_the_desk(&format!("/v1/billing/failures/{payment}"), other).await?.done()?;
    let debt = w.debt(1).await?;
    ensure!(debt["opened_on"] == today.to_string(), "the days before a person said so count against them: {debt}");
    w.days(3).await?;
    ensure!(w.times_taken().await? == 2, "the card nobody could ask was asked again");
    ensure!(w.cash(1, PRICE).await?, "the desk could not take what is owed");
    ensure!(w.has_no_debt(1).await?, "it is paid, and they are still a debtor");
    w.proven().await
}

/// Several in a row are turned down for the same reason, so it is hardly about each of them. The run stops, nobody is a debtor,
/// and once the kind of card is switched on and a person lets the run go on, each of them is charged once.
#[tokio::test]
async fn several_turned_down_alike_stop_the_run_and_are_charged_once_later() -> Result<()> {
    const PAYERS: usize = 8;
    let mut w = World::open(vec![Member::card(); PAYERS]).await?;
    w.bank(Event::KindOff { method: "visa".into(), off: true }).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.run_in(&run, &["paused"]).await?;
    w.quiet().await?;
    for _ in 0..3 {
        ensure!(w.run_in(&run, &["paused", "running", "done"]).await?["state"] == "paused", "the run went on by itself");
        for n in 0..PAYERS {
            ensure!(w.has_no_debt(n).await?, "payer {n} is a debtor, and no bank was asked");
        }
        w.days(1).await?;
    }
    w.bank(Event::KindOff { method: "visa".into(), off: false }).await?;
    w.act(&run, json!({ "action": "resume" })).await?;
    w.finished(&run).await?;
    for n in 0..PAYERS {
        ensure!(w.times_taken_from(n).await? == 1 && w.owes(n).await? == 0, "payer {n} was charged {} times", w.times_taken_from(n).await?);
        ensure!(w.has_no_debt(n).await? && w.to_decide(n).await?.is_empty(), "payer {n} has paid, and a list still has them");
    }
    w.rest().await?;
    w.proven().await
}

/// The first of three is charged, nobody hears of it, and then the key is refused for everybody. That no was never said about
/// the first charge, which stays open. The two others were never asked for. Once the key works, each is taken once.
#[tokio::test]
async fn a_charge_without_an_end_is_not_one_that_was_never_tried() -> Result<()> {
    let mut w = World::open(vec![Member::card(), Member::card(), Member::card()]).await?;
    let run = w.preview().await?;
    w.goes_silent(0, true).await?;
    w.charges_wait(1, true).await?;
    w.charges_wait(2, true).await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.until_one_stands_at_the_door(1).await?;
    w.until_one_stands_at_the_door(2).await?;
    for _ in 0..600 {
        if w.times_taken().await? == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ensure!(w.times_taken().await? == 1, "the first charge was not made, so this story shows nothing");
    w.bank(Event::KeysRefused(true)).await?;
    w.speaks(0).await?;
    w.charges_wait(1, false).await?;
    w.charges_wait(2, false).await?;
    w.run_in(&run, &["paused"]).await?;
    let first = w.payment(0).await?["id"].as_str().context("the first charge is not in Harbor")?.to_string();
    w.until_asked_to_the_end(&first).await?;
    causes(ALARM, 3)?;
    w.grumbles = &[ALARM];
    for _ in 0..3 {
        ensure!(w.is_open(&first).await? && w.payments(0).await?.len() == 1, "nobody knows how the first charge ended, and Harbor says that it does");
        ensure!(w.has_no_debt(1).await? && w.has_no_debt(2).await?, "the club's key was refused, and a member is a debtor for it");
        w.nights_without_word(1).await?;
    }
    w.grumbles = &[];
    w.bank(Event::KeysRefused(false)).await?;
    w.at_the_desk(&format!("/v1/clubs/{}/billing/works-again", w.club), json!({ "runs": [run] })).await?.done()?;
    w.finished(&run).await?;
    w.days(2).await?;
    for n in 0..3 {
        ensure!(w.times_taken_from(n).await? == 1, "payer {n} was charged {} times", w.times_taken_from(n).await?);
    }
    w.rest().await?;
    w.proven().await
}

/// One card pays at two clubs, and the provider turns down the charge of the first without asking the bank. That says nothing
/// about the card, so the second club takes its month on the same day. The first takes its own once a person says so.
#[tokio::test]
async fn a_charge_that_was_not_tried_holds_the_card_at_that_club_only() -> Result<()> {
    let more = vec![Month::new(0, 1, "USD", 4_900).with_the_card_of_the_first_club(), Month::new(1, 1, "USD", 4_900).with_the_card_of_the_first_club()];
    let mut p = Places::open(2, &[Club::new("Tidewater South", "USD")], more).await?;
    p.w.next(0, vec![Next::TurnDown("905_3".into())]).await?;
    let first = p.preview(0).await?;
    p.w.act(&first, json!({ "action": "start" })).await?;
    p.finish(&[first]).await?;
    let second = p.preview(1).await?;
    p.w.act(&second, json!({ "action": "start" })).await?;
    p.finish(&[second]).await?;
    p.w.days(3).await?;
    p.has_paid(0, 0).await?;
    p.has_paid(2, 1).await?;
    ensure!(p.w.has_no_debt(0).await?, "no bank was asked, and they are a debtor at the first club");
    let waits = p.w.to_decide(0).await?;
    ensure!(waits.len() == 1 && waits[0]["kind"] == "refused", "nobody is told of the charge that was not tried: {waits:?}");
    let path = format!("/v1/billing/failures/{}", waits[0]["payment_id"].as_str().unwrap_or_default());
    p.w.at_the_desk(&path, json!({ "action": "again", "reason": "The provider was asked" })).await?.done()?;
    p.w.deliver().await?;
    p.proven(&[0, 1]).await
}
