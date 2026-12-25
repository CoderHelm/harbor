//! The provider takes the money at once and answers late, or never. Harbor asks for nothing twice, and until it knows
//! it says that it does not know.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::world::{Member, PRICE, Reply, World, says, token};
use serde_json::{Value, json};

/// How long the provider takes for each member. Harbor stops waiting after forty seconds.
const TAKES: [Option<u64>; 4] = [Some(5), Some(29), Some(95), None];
/// The one of whom no request arrives, and nobody hears that either.
const LOST: usize = TAKES.len();
const LOCKER: i64 = 2_500;
/// Whoever presses the button for a charge has an answer after this, also when the provider has given none.
const ANSWERED_WITHIN: Duration = Duration::from_secs(15);

async fn a_slow_provider(stripe: bool) -> Result<World> {
    let members = vec![Member::card(); LOST + 1];
    let w = if stripe { World::open_with_stripe(members).await? } else { World::open(members).await? };
    for (n, seconds) in TAKES.into_iter().enumerate() {
        w.bank(Event::Slow { token: token(n), seconds, once: seconds.is_some() }).await?;
    }
    w.charges_are_lost(LOST, true).await?;
    w.bank(Event::Slow { token: token(LOST), seconds: None, once: false }).await?;
    Ok(w)
}

/// While an answer is missing nobody is told that it was paid or refused, and nothing else takes the money.
async fn says_that_it_does_not_know(w: &World, n: usize) -> Result<()> {
    let p = w.payments(n).await?.into_iter().next_back().context("there is no payment")?;
    let state = p["state"].as_str().unwrap_or_default();
    ensure!(matches!(state, "sent" | "unknown"), "nobody knows how a charge ended, and Harbor says it is {state}: {p}");
    let said = says(&p).to_lowercase();
    ensure!(!said.contains("declined") && !said.contains("refused"), "nobody refused anything: {p}");
    Ok(())
}

async fn is_paid(w: &World, n: usize) -> Result<bool> {
    Ok(w.payments(n).await?.last().is_some_and(|p| p["state"] == "paid"))
}

/// Waits until Harbor has the answers that can come in time, and looks at the others all the while.
async fn until_these_are_paid(w: &World, members: &[usize]) -> Result<()> {
    for _ in 0..90 {
        let mut paid = true;
        for n in 0..=LOST {
            // The payment of a moment ago may be paid between two looks.
            if members.contains(&n) {
                paid &= is_paid(w, n).await?;
            } else if !w.payments(n).await?.is_empty() {
                says_that_it_does_not_know(w, n).await?;
            }
        }
        if paid {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    anyhow::bail!("{members:?} are not paid after a minute and a half, and the provider answered long ago")
}

async fn asked(w: &World, n: usize) -> Result<u32> {
    let all: HashMap<String, u32> = w.requests_to_charge().await?;
    Ok(all.get(&token(n)).copied().unwrap_or(0))
}

/// From the moment on in which Harbor gave up waiting: it finds out by itself what it can, and lists the rest.
/// With `finds_all` the provider can be asked for a payment by its number, so after a night nothing is left open.
async fn all_ends_well(mut w: World, amount: i64, bills: &[Value], finds_all: bool) -> Result<()> {
    until_these_are_paid(&w, &[0, 1]).await?;
    for n in [0, 1] {
        ensure!(asked(&w, n).await? == 1, "the charge of Ada{n} was answered in time, and asked for {} times", asked(&w, n).await?);
    }
    // Harbor has given up waiting for the others by now, and the late answer of one goes to nobody.
    tokio::time::sleep(Duration::from_secs(45)).await;
    for n in [3, LOST] {
        says_that_it_does_not_know(&w, n).await?;
        let bill = bills.get(n).and_then(Value::as_str);
        let again = w.charge(n, amount, bill).await?;
        ensure!((400..500).contains(&again.status), "a card whose charge has no answer could be charged again: {} {}", again.status, again.body);
    }
    w.nights_without_word(1).await?;
    ensure!(is_paid(&w, 2).await?, "the provider answers again, and Harbor did not find out by itself what became of it: {:?}", w.payments(2).await?);
    if finds_all {
        ensure!(is_paid(&w, 3).await?, "the provider can say that it took the money, and Harbor did not find out: {:?}", w.payments(3).await?);
        let lost = w.payments(LOST).await?;
        ensure!(
            lost.last().is_some_and(|p| p["state"] == "missed"),
            "the provider can say that it never had the charge, and Harbor did not find out: {lost:?}"
        );
    } else {
        says_that_it_does_not_know(&w, 3).await?;
    }
    // The notice comes for what was taken. Of the last one nobody ever hears.
    w.deliver().await?;
    ensure!(is_paid(&w, 3).await?, "the notice came, and the charge is not paid: {:?}", w.payments(3).await?);
    if !finds_all {
        says_that_it_does_not_know(&w, LOST).await?;
    }
    for n in 0..LOST {
        ensure!(w.times_taken_from(n).await? == 1, "Ada{n} paid {} times", w.times_taken_from(n).await?);
    }
    w.live_on(1, true).await?;
    w.a_person_ends_the_others().await?;
    w.proven().await
}

async fn a_run_with_slow_answers(stripe: bool) -> Result<()> {
    let mut w = a_slow_provider(stripe).await?;
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.asked_all(&run).await?;
    all_ends_well(w, PRICE, &[], stripe).await
}

#[tokio::test]
async fn a_run_is_answered_late_or_never() -> Result<()> {
    a_run_with_slow_answers(false).await
}

#[tokio::test]
async fn a_run_is_answered_late_or_never_at_stripe() -> Result<()> {
    a_run_with_slow_answers(true).await
}

async fn is_answered(w: &World, n: usize, bill: Option<&str>) -> Result<Reply> {
    tokio::time::timeout(ANSWERED_WITHIN, w.press_to_charge(n, LOCKER, bill))
        .await
        .with_context(|| format!("NO ANSWER AT THE DESK: whoever charged Ada{n} heard nothing for {ANSWERED_WITHIN:?}"))?
}

/// Staff press the button for five people at once, and go on working while the provider is slow. Harbor says after ten
/// seconds at the latest that it has no answer yet, and goes on asking behind it.
#[tokio::test]
async fn staff_charge_and_are_answered_late_or_never() -> Result<()> {
    let mut w = a_slow_provider(false).await?;
    let mut bills = Vec::new();
    for n in 0..=LOST {
        bills.push(Value::from(w.rents_a_locker(n, LOCKER).await?));
    }
    let bill = |n: usize| bills[n].as_str();
    let (a, b, c, d, e) = tokio::try_join!(
        is_answered(&w, 0, bill(0)),
        is_answered(&w, 1, bill(1)),
        is_answered(&w, 2, bill(2)),
        is_answered(&w, 3, bill(3)),
        is_answered(&w, LOST, bill(LOST)),
    )?;
    for said in [a, b, c, d, e] {
        // Whoever pressed has an answer. It is no error, and claims nothing that nobody knows.
        let said = said.done()?;
        ensure!(matches!(said["state"].as_str(), Some("sent" | "unknown" | "paid")), "whoever pressed the button was told {said}");
    }
    all_ends_well(w, LOCKER, &bills, false).await
}
