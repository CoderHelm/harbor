//! Stories of the path Harbor takes on AWS: files that wake functions, queues that hand things over
//! twice, late or not at all, and functions that are stopped where they are. `PROOF_PATH=aws` runs them.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use harbor_proof::asks::Asks;
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::cloud::{Cloud, Post};
use harbor_proof::many::{MANY, ONE_PART};
use harbor_proof::page::{Habits, OnPage};
use harbor_proof::unbilled::{Decides, Unbilled};
use harbor_proof::world::{FINANCE, Member, PRICE, World};
use serde_json::json;

/// What a locker costs.
const LOCKER: i64 = 2_500;

fn on_aws() -> bool {
    let there = std::env::var("PROOF_PATH").is_ok();
    if !there {
        eprintln!("this story is about the functions, and is run with PROOF_PATH=aws");
    }
    there
}

async fn club(n: usize) -> Result<Option<(World, Arc<Cloud>)>> {
    if !on_aws() {
        return Ok(None);
    }
    let w = World::open(vec![Member::card(); n]).await?;
    let cloud = w.cloud().context("the functions were not started")?;
    Ok(Some((w, cloud)))
}

async fn taken(w: &World) -> Result<usize> {
    Ok(w.book().await?.charges.iter().filter(|c| c.state == State::Taken).count())
}

#[tokio::test]
async fn every_message_comes_twice() -> Result<()> {
    let Some((mut w, cloud)) = club(3).await? else { return Ok(()) };
    cloud.post("payments", &[Post::Twice, Post::Repeated, Post::Twice, Post::Repeated]);
    cloud.post("jobs", &[Post::Repeated, Post::Twice, Post::Repeated, Post::Twice, Post::Repeated, Post::Twice]);
    w.bill().await?;
    w.days(2).await?;
    ensure!(taken(&w).await? == 3, "the provider took {} payments of 3", taken(&w).await?);
    w.proven().await
}

#[tokio::test]
async fn messages_come_late_and_in_another_order() -> Result<()> {
    let Some((mut w, cloud)) = club(4).await? else { return Ok(()) };
    let late = |s| Post::Late(Duration::from_secs(s));
    cloud.post("payments", &[late(9), late(1), late(5)]);
    cloud.post("jobs", &[late(3), late(0), late(6), late(1), late(4)]);
    w.bill().await?;
    w.days(2).await?;
    assert_eq!(taken(&w).await?, 4);
    w.proven().await
}

/// The provider took the money, and the function was stopped before it could write that down.
#[tokio::test]
async fn the_function_that_charges_is_stopped_anywhere() -> Result<()> {
    for after in [1, 5, 10, 20, 40, 80, 160, 320] {
        let Some((mut w, cloud)) = club(2).await? else { return Ok(()) };
        cloud.stop("payments", Duration::from_millis(after));
        cloud.stop("payments", Duration::from_millis(after * 2));
        w.bill().await?;
        w.days(2).await?;
        ensure!(taken(&w).await? == 2, "stopped after {after} ms, the provider took {} payments", taken(&w).await?);
        w.proven().await.with_context(|| format!("stopped after {after} ms"))?;
    }
    Ok(())
}

/// What a run leaves behind in the files is another function's. Whoever takes money there later may not need more of it than
/// the template allows.
#[tokio::test]
async fn staff_and_a_payer_can_pay_where_a_run_has_started() -> Result<()> {
    let Some((mut w, _)) = club(2).await? else { return Ok(()) };
    w.next(1, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    w.deliver().await?;
    ensure!(taken(&w).await? == 1, "the run was to take one payment of two, so this story shows nothing");
    let locker = w.rents_a_locker(0, LOCKER).await?;
    ensure!(w.charge(0, LOCKER, Some(&locker)).await?.went()?, "THE DESK CANNOT CHARGE A CARD");
    let link = w.link_to_pay(1, "card", Habits { shows_begun: true, remembers_begun: true }).await?;
    let page = w.page_behind(&link).await.context("A PAYER CANNOT OPEN THE PAGE TO PAY ON")?;
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page takes no card");
    w.comes_back(&link).await?;
    w.deliver().await?;
    w.days(2).await?;
    w.proven().await
}

/// A charge that was saved right before a stop is asked for by the regular work once it is ten minutes old, and then the
/// run ends with everybody paid once.
async fn asked_for_after_all(w: &mut World, run: &str) -> Result<()> {
    for _ in 0..2 {
        w.minutes(11)?;
        w.nightly().await?;
    }
    w.finished(run).await?;
    ensure!(taken(w).await? == 3, "the provider took {} payments of 3", taken(w).await?);
    Ok(())
}

/// The payers whose charge was saved and never asked for. The run still goes on and names them, and nobody at the desk can
/// charge them as well.
async fn nobody_else_may(w: &World, run: &str, time: u32) -> Result<Vec<usize>> {
    let now = w.get(&format!("/v1/billing/runs/{run}")).await?;
    ensure!(now["state"] == "running" && now["failure"].is_null(), "somebody is not charged yet, and the run says {now}");
    let page = w.get(&format!("/v1/billing/runs/{run}/items?state=charging&limit=200")).await?;
    let named = page["items"].as_array().context("the run names nobody")?;
    let charges = w.book().await?.charges;
    let mut left = Vec::new();
    for n in 0..3 {
        let payment = w.payment(n).await?;
        if payment["state"] != "sent" {
            continue;
        }
        ensure!(charges.iter().all(|c| payment["id"] != c.reference.as_str()), "the provider was asked, so this story shows nothing");
        let item = named.iter().find(|i| i["account_id"] == w.account(n));
        let item = item.with_context(|| format!("the run does not name payer {n} as one that is being charged: {page}"))?;
        ensure!(item["payment_id"] == payment["id"] && item["payer"].as_str().is_some_and(|p| !p.is_empty()), "the run names somebody else: {item}");
        let bill = w.bill_for(n).await?;
        let for_the_bill = w.charge(n, PRICE, Some(&bill)).await?;
        let for_none = w.charge_also(n, PRICE, &format!("by-hand-{n}-{time}"), json!({ "again": true })).await?;
        for said in [for_the_bill, for_none] {
            ensure!(said.status == 409 && said.body.to_string().contains("still on its way"), "a press by hand was answered {}: {}", said.status, said.body);
        }
        ensure!(w.payments(n).await?.len() == 1, "a press by hand made one more payment");
        left.push(n);
    }
    ensure!(!left.is_empty() && named.len() == left.len(), "{left:?} wait to be asked for, and the run names {}", named.len());
    ensure!(w.book().await?.charges.len() == charges.len(), "a press by hand took money");
    Ok(left)
}

/// The function has saved a charge and is stopped before it asks anybody for it.
#[tokio::test]
async fn a_run_is_stopped_between_saving_a_charge_and_asking_for_it() -> Result<()> {
    let Some((mut w, cloud)) = club(3).await? else { return Ok(()) };
    let run = w.preview().await?;
    cloud.stop_before_asking();
    w.act(&run, json!({ "action": "start" })).await?;
    w.until_quiet(Duration::from_secs(1)).await?;
    ensure!(cloud.stopped_before_saving() == 1, "no function was stopped, so this story shows nothing");
    let left = nobody_else_may(&w, &run, 1).await?;
    // Within ten minutes the regular work leaves them alone as well.
    w.minutes(8)?;
    w.nightly().await?;
    w.until_quiet(Duration::from_secs(1)).await?;
    ensure!(nobody_else_may(&w, &run, 2).await? == left, "within ten minutes something became of a charge nobody was asked for");
    asked_for_after_all(&mut w, &run).await?;
    w.days(2).await?;
    w.proven().await
}

#[tokio::test]
async fn the_function_that_bills_is_stopped_anywhere() -> Result<()> {
    for after in [5, 20, 60, 120, 250, 500, 1000] {
        let Some((mut w, cloud)) = club(3).await? else { return Ok(()) };
        let run = w.preview().await?;
        for _ in 0..2 {
            cloud.stop("worker", Duration::from_millis(after));
        }
        w.act(&run, json!({ "action": "start" })).await?;
        w.until_quiet(Duration::from_secs(1)).await?;
        asked_for_after_all(&mut w, &run).await?;
        w.days(2).await?;
        w.proven().await.with_context(|| format!("stopped after {after} ms"))?;
    }
    Ok(())
}

/// A file nobody was told of. The charge was never made, or its answer never read, and either way
/// a person sees it or Harbor asks again.
#[tokio::test]
async fn a_message_is_lost() -> Result<()> {
    for queue in ["payments", "jobs"] {
        let Some((mut w, cloud)) = club(2).await? else { return Ok(()) };
        let run = w.preview().await?;
        if queue == "payments" {
            cloud.post(queue, &[Post::Lost]);
        }
        w.act(&run, json!({ "action": "start" })).await?;
        if queue == "jobs" {
            // The job that runs the bills is on its way by now, and the next one is an answer.
            cloud.post(queue, &[Post::Lost]);
        }
        w.until_quiet(Duration::from_secs(20)).await?;
        w.days(3).await?;
        w.proven().await.with_context(|| format!("a message in {queue} was lost"))?;
    }
    Ok(())
}

/// Staff press twice while the first press is still in a queue.
/// The provider has been asked and says nothing yet. A second press at that moment asks it for nothing.
#[tokio::test]
async fn staff_press_twice_while_the_provider_says_nothing() -> Result<()> {
    let Some((mut w, _)) = club(1).await? else { return Ok(()) };
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    w.bank(Event::AnswersWait { on: true }).await?;
    let (a, b) = tokio::join!(w.press_to_charge(0, PRICE, None), w.press_to_charge(0, PRICE, None));
    let went = [a?.went()?, b?.went()?];
    tokio::time::sleep(Duration::from_secs(3)).await;
    w.bank(Event::AnswersWait { on: false }).await?;
    w.quiet().await?;
    ensure!(taken(&w).await? == 1, "staff pressed twice, and the provider took {} payments", taken(&w).await?);
    ensure!(went.iter().filter(|w| **w).count() == 1, "one of the two was to be refused: {went:?}");
    w.days(2).await?;
    w.proven().await
}

#[tokio::test]
async fn staff_press_again_while_a_charge_waits_in_a_queue() -> Result<()> {
    let Some((mut w, cloud)) = club(1).await? else { return Ok(()) };
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    cloud.post("payments", &[Post::Late(Duration::from_secs(4))]);
    let (a, b) = tokio::join!(w.charge(0, PRICE, None), w.charge(0, PRICE, None));
    a?.went()?;
    b?.went()?;
    w.days(2).await?;
    w.proven().await
}

#[tokio::test]
async fn a_refund_comes_twice_and_its_function_is_stopped() -> Result<()> {
    let Some((mut w, cloud)) = club(1).await? else { return Ok(()) };
    w.bill().await?;
    let payment = w.payment(0).await?["id"].as_str().unwrap_or_default().to_string();
    cloud.post("payments", &[Post::Twice, Post::Repeated]);
    cloud.stop("payments", Duration::from_millis(30));
    w.refund(0, &payment, false).await?;
    w.days(2).await?;
    w.bank(Event::Payout).await?;
    w.deliver().await?;
    w.proven().await
}

#[tokio::test]
async fn everything_stops_in_the_middle_of_a_run() -> Result<()> {
    for after in [50, 300, 900] {
        let Some((mut w, _)) = club(3).await? else { return Ok(()) };
        let run = w.preview().await?;
        w.act(&run, json!({ "action": "start" })).await?;
        tokio::time::sleep(Duration::from_millis(after)).await;
        w.power_cut().await?;
        w.start().await?;
        w.finished(&run).await?;
        w.days(2).await?;
        w.proven().await.with_context(|| format!("everything stopped after {after} ms"))?;
    }
    Ok(())
}

/// Somebody is about to press for something, at a club that pays through the functions.
async fn about_to_ask(refund: bool) -> Result<Option<(World, Arc<Cloud>, Asks)>> {
    let Some((mut w, cloud)) = club(1).await? else { return Ok(None) };
    let asks = Asks::next(&mut w, refund).await?;
    Ok(Some((w, cloud, asks)))
}

/// The keys are good again, and it must have been done once.
async fn is_done_once(mut w: World, asks: &Asks) -> Result<()> {
    w.bank(Event::KeysRefused(false)).await?;
    asks.is_done_once(&mut w).await?;
    w.proven().await
}

/// The provider did it, the function stops right before it saves that, and its message is handed over again at once.
async fn is_asked_again(refund: bool) -> Result<()> {
    let Some((mut w, cloud, asks)) = about_to_ask(refund).await? else { return Ok(()) };
    cloud.stop_before_saving(1, false);
    asks.press(&mut w).await?;
    w.quiet().await?;
    ensure!(cloud.stopped_before_saving() == 1, "no function was stopped, so this story shows nothing");
    is_done_once(w, &asks).await
}

#[tokio::test]
async fn a_charge_nobody_saved_is_not_made_twice() -> Result<()> {
    is_asked_again(false).await
}

#[tokio::test]
async fn a_refund_nobody_saved_is_not_given_twice() -> Result<()> {
    is_asked_again(true).await
}

/// How much later somebody gets the message again.
#[derive(Clone, Copy, Debug)]
enum Later {
    Seconds,
    Hours,
    /// It lay in the holding queue until a person sent it back.
    Days,
}

/// The provider did what it was asked, the function stops right before it saves that, and by the time the
/// message is handed over again the keys are refused. That no says nothing about the first time.
async fn is_asked_again_with_refused_keys(refund: bool, later: Later) -> Result<()> {
    let Some((mut w, cloud, asks)) = about_to_ask(refund).await? else { return Ok(()) };
    w.bank(Event::KeysRefusedAfterNext { hours: 24 * 30 }).await?;
    cloud.stop_before_saving(1, !matches!(later, Later::Seconds));
    asks.press(&mut w).await?;
    ensure!(asks.done(&w).await? == 1 && cloud.stopped_before_saving() == 1, "nothing was done and lost, so this story shows nothing");
    match later {
        Later::Seconds => {}
        Later::Hours => w.minutes(6 * 60)?,
        Later::Days => w.nights_without_word(3).await?,
    }
    cloud.hand_on();
    tokio::time::sleep(Duration::from_millis(200)).await;
    w.quiet().await?;
    is_done_once(w, &asks).await
}

#[tokio::test]
async fn a_charge_nobody_saved_is_not_made_again_when_the_keys_are_refused() -> Result<()> {
    is_asked_again_with_refused_keys(false, Later::Seconds).await
}

#[tokio::test]
async fn a_charge_nobody_saved_is_not_made_again_hours_later() -> Result<()> {
    is_asked_again_with_refused_keys(false, Later::Hours).await
}

#[tokio::test]
async fn a_charge_nobody_saved_is_not_made_again_from_the_holding_queue() -> Result<()> {
    is_asked_again_with_refused_keys(false, Later::Days).await
}

#[tokio::test]
async fn a_refund_nobody_saved_is_not_made_again_when_the_keys_are_refused() -> Result<()> {
    is_asked_again_with_refused_keys(true, Later::Seconds).await
}

#[tokio::test]
async fn a_refund_nobody_saved_is_not_made_again_hours_later() -> Result<()> {
    is_asked_again_with_refused_keys(true, Later::Hours).await
}

#[tokio::test]
async fn a_refund_nobody_saved_is_not_made_again_from_the_holding_queue() -> Result<()> {
    is_asked_again_with_refused_keys(true, Later::Days).await
}

/// Two functions get the same message at the same moment. One is told that it was done and the other that
/// the keys are refused, and either of them can be the last to save what it heard before anybody reads it.
async fn two_hear_different_answers(refund: bool, refusal_last: bool) -> Result<()> {
    let Some((mut w, cloud, asks)) = about_to_ask(refund).await? else { return Ok(()) };
    w.bank(Event::KeysRefusedAfterNext { hours: 24 }).await?;
    w.bank(Event::AnswersHeld { refusals: true, others: true }).await?;
    cloud.post("payments", &[Post::Twice]);
    // Nobody reads what was saved before both had their say.
    cloud.post("jobs", &[Post::Late(Duration::from_secs(8)), Post::Late(Duration::from_secs(8))]);
    let provider = w.provider_side();
    let both = async {
        // A Harbor that lets only one of them ask is right as well, and then there is one answer.
        provider.answers_ready(2).await?;
        provider.bank(Event::AnswersHeld { refusals: refusal_last, others: !refusal_last }).await?;
        for _ in 0..60 {
            if cloud.answers_saved() > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        provider.bank(Event::AnswersHeld { refusals: false, others: false }).await
    };
    let (pressed, held) = tokio::join!(asks.press(&mut w), both);
    pressed?;
    held?;
    ensure!(asks.done(&w).await? == 1, "it was not done once, so this story shows nothing");
    is_done_once(w, &asks).await
}

/// The same for the charge of a run. The refusal is about the club, so the run stops and the charge counts as never tried,
/// though the other function was told that it was taken. Once the key works, the run must not take the month again.
async fn two_hear_different_answers_in_a_run(refusal_last: bool) -> Result<()> {
    let Some((mut w, cloud)) = club(1).await? else { return Ok(()) };
    let run = w.preview().await?;
    w.bank(Event::KeysRefusedAfterNext { hours: 24 }).await?;
    w.bank(Event::AnswersHeld { refusals: true, others: true }).await?;
    cloud.post("payments", &[Post::Twice]);
    let provider = w.provider_side();
    let both = async {
        provider.answers_ready(2).await?;
        provider.bank(Event::AnswersHeld { refusals: refusal_last, others: !refusal_last }).await?;
        tokio::time::sleep(Duration::from_secs(4)).await;
        provider.bank(Event::AnswersHeld { refusals: false, others: false }).await
    };
    let (started, held) = tokio::join!(w.act(&run, json!({ "action": "start" })), both);
    started?;
    held?;
    w.quiet().await?;
    ensure!(taken(&w).await? == 1, "it was not taken once, so this story shows nothing");
    w.bank(Event::KeysRefused(false)).await?;
    let path = format!("/v1/clubs/{}/billing/works-again", w.club);
    let waits = w.get(&path).await?;
    let runs: Vec<_> = waits["runs"].as_array().into_iter().flatten().map(|r| r["run_id"].clone()).collect();
    // Without a run that waits it may say that nothing is refused, which is right as well.
    let said = w.at_the_desk(&path, json!({ "runs": runs })).await?;
    ensure!(said.status < 300 || (said.status == 409 && runs.is_empty()), "the key works, and Harbor answers {}: {}", said.status, said.body);
    w.finished(&run).await?;
    w.days(2).await?;
    ensure!(taken(&w).await? == 1, "one month was taken {} times", taken(&w).await?);
    w.rest().await?;
    w.proven().await
}

#[tokio::test]
async fn a_month_two_functions_ask_for_is_taken_once_when_one_hears_that_the_key_is_refused() -> Result<()> {
    for refusal_last in [true, false] {
        two_hear_different_answers_in_a_run(refusal_last).await.with_context(|| format!("the refusal comes last: {refusal_last}"))?;
    }
    Ok(())
}

#[tokio::test]
async fn a_charge_two_functions_ask_for_is_made_once() -> Result<()> {
    for refusal_last in [true, false] {
        two_hear_different_answers(false, refusal_last).await.with_context(|| format!("the refusal comes last: {refusal_last}"))?;
    }
    Ok(())
}

#[tokio::test]
async fn a_refund_two_functions_ask_for_is_made_once() -> Result<()> {
    for refusal_last in [true, false] {
        two_hear_different_answers(true, refusal_last).await.with_context(|| format!("the refusal comes last: {refusal_last}"))?;
    }
    Ok(())
}

/// The question to charge a card waited on its way, and the card was deleted at the provider meanwhile. It comes there
/// after all, sooner or later. Nobody could call it back, so the money may be taken, and then it is paid and not owed as well.
async fn a_question_comes_late(rounds: u32, nights: u32) -> Result<()> {
    let Some((mut w, cloud)) = club(1).await? else { return Ok(()) };
    cloud.stop_before_saving(0, true);
    cloud.stop("payments", Duration::ZERO);
    let run = w.preview().await?;
    w.act(&run, json!({ "action": "start" })).await?;
    w.until_quiet(Duration::from_secs(5)).await?;
    ensure!(taken(&w).await? == 0, "the question had arrived already, so this story shows nothing");
    w.staff_may_not_remove_card(0).await?;
    w.card_is_gone(0).await?;
    for _ in 0..rounds {
        w.minutes(11)?;
        w.nightly().await?;
    }
    w.nights_without_word(nights).await?;
    cloud.hand_on();
    tokio::time::sleep(Duration::from_millis(200)).await;
    w.quiet().await?;
    let came = taken(&w).await?;
    ensure!(came <= 1, "one question took the money {came} times");
    w.live_on(2, true).await?;
    w.a_person_ends_the_others().await?;
    ensure!(taken(&w).await? == came, "the card was removed, and charged again");
    let owes = if came == 1 { 0 } else { PRICE };
    ensure!(w.owes(0).await? == owes, "the money was taken {came} times, and Harbor says that {} is owed", w.owes(0).await?);
    w.proven().await
}

#[tokio::test]
async fn a_question_that_comes_between_two_rounds_is_paid_once() -> Result<()> {
    a_question_comes_late(1, 0).await
}

#[tokio::test]
async fn a_question_that_comes_after_two_rounds_is_paid_once_or_owed_once() -> Result<()> {
    a_question_comes_late(2, 0).await
}

#[tokio::test]
async fn a_question_that_comes_days_later_is_paid_once_or_owed_once() -> Result<()> {
    a_question_comes_late(2, 3).await
}

/// March of more members than one part has is open, and a person has looked at it.
async fn march_of_many() -> Result<Option<(World, Arc<Cloud>, Vec<Unbilled>)>> {
    if !on_aws() {
        return Ok(None);
    }
    let (w, all) = World::with_march_of_many_open().await?;
    let cloud = w.cloud().context("the functions were not started")?;
    Ok(Some((w, cloud, all)))
}

/// A person bills them all in one press. The function has saved the first hundred and is stopped in the middle of the next ones.
/// Its message comes again, and comes once more after that. Nobody is billed twice, and the regular work does the rest.
#[tokio::test]
async fn the_function_that_bills_many_is_stopped_in_the_middle() -> Result<()> {
    let Some((w, cloud, all)) = march_of_many().await? else { return Ok(()) };
    let look = w.looks_at_many(FINANCE, Decides::ToBill, &all).await?;
    let in_the_way = w.stands_at(&all[usize::try_from(ONE_PART)? + 20]).await?;
    cloud.post("jobs", &[Post::Repeated; 4]);
    let said = w.decides_for_many(FINANCE, Decides::ToBill, &all, &look).await?;
    w.who_is_held_up().await?;
    let done = w.many_done_so_far(&said).await?;
    ensure!(done == ONE_PART, "it was to stand in the middle of the second part, and {done} are done, so this story shows nothing");
    cloud.stops_now("worker");
    in_the_way.goes().await?;
    w.quiet().await?;
    eprintln!("the message came again, and {} are done", w.many_done_so_far(&said).await?);
    ensure!(w.the_newest_work_goes_on().await? == (MANY as i64, 0), "the rest was to be billed by the regular work");
    w.march_of_many_was_billed_once(&all).await
}

/// The function has time for one part only. It hands the rest to the next one by itself, and nobody waits for the regular work.
#[tokio::test]
async fn the_function_that_bills_many_hands_on_what_it_has_no_time_for() -> Result<()> {
    let Some((w, cloud, all)) = march_of_many().await? else { return Ok(()) };
    let look = w.looks_at_many(FINANCE, Decides::ToBill, &all).await?;
    // It keeps a minute and a half for itself, and begins no part in the last minute before that.
    cloud.has_only("worker", Some(Duration::from_secs(140)));
    let said = w.decides_for_many(FINANCE, Decides::ToBill, &all, &look).await?;
    ensure!(w.many_are_done(FINANCE, &said).await? == (MANY as i64, 0), "all of them were to be billed");
    let times = cloud.jobs_about(said.body["job_id"].as_str().context("the work has no number")?);
    ensure!(times >= 2, "the work was handed on {times} times and not twice, so this story shows nothing");
    cloud.has_only("worker", None);
    w.march_of_many_was_billed_once(&all).await
}
