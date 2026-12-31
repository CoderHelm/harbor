//! Stories of an installation that lived for some months under the release from before, and is updated.
//! Whatever that release knew about a card or bank account still counts: nothing blocked is charged,
//! nobody is charged a second time that day, and whoever is held stands on a list until a person lets
//! them go. Everybody else is charged as ever, since refusing all of them would keep that promise too.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Event, Next, State};
use harbor_proof::beside::Stop;
use harbor_proof::page::{Habits, OnPage};
use harbor_proof::stopped::Saving;
use harbor_proof::world::{Member, PRICE, World, causes, token};
use serde_json::json;

const LOCKER: i64 = 5_000;

async fn refused(w: &World, n: usize, why: &str, times: usize) -> Result<()> {
    w.next(n, vec![Next::Refuse(why.into()); times]).await
}

/// Staff charge what a member owes, and the provider is asked, whatever it says.
async fn staff_charge(w: &World, n: usize, amount: i64) -> Result<()> {
    let before = w.now()?;
    w.charge(n, amount, None).await?.done()?;
    ensure!(w.asked_since(n, before).await?.len() == 1, "the provider was not asked, so this story is not what it says");
    Ok(())
}

/// Presses Charge now for somebody who may not be charged.
async fn staff_may_not(w: &World, n: usize, amount: i64) -> Result<()> {
    let before = w.now()?;
    let went = w.charge(n, amount, None).await?.went()?;
    ensure!(!went && w.asked_since(n, before).await?.is_empty(), "staff could charge member {n}, who may not be charged");
    Ok(())
}

async fn rents_and_is_charged(w: &mut World, n: usize) -> Result<()> {
    w.rents_a_locker(n, LOCKER).await?;
    staff_charge(w, n, LOCKER).await
}

/// Everybody has paid all they were billed, and the books agree.
async fn all_is_paid(mut w: World, members: usize) -> Result<()> {
    w.rest().await?;
    for n in 0..members {
        ensure!(w.owes(n).await? == 0, "member {n} still owes {}", w.owes(n).await?);
    }
    w.holds().await?;
    w.proven().await
}

const HEALTHY: usize = 0;
const STOLEN: usize = 1;
/// Their bank says that nobody may take anything from the account any more.
const REVOKED: usize = 2;
/// Refused six times within 30 days.
const TIRED: usize = 3;
/// Refused by a step on the morning of the update.
const THIS_MORNING: usize = 4;
const DISPUTED: usize = 5;
/// A debit that had arrived was returned.
const RETURNED: usize = 6;
/// Refused five times within 30 days, so there is one more try.
const NEARLY: usize = 7;

/// Two months under the release from before, in which everything went wrong that can. It is the first
/// of May, the work of the night is done, and the club is not updated yet.
async fn a_club_with_a_past() -> Result<World> {
    let (card, debit) = (Member::card, Member::debit);
    let mut w = World::open_under_the_older(vec![card(), card(), debit(), card(), card(), card(), debit(), card()]).await?;
    w.bill().await?;
    w.debits_arrive().await?;
    w.until("2031-04-01", true).await?;
    refused(&w, STOLEN, "stolen_card", 1).await?;
    refused(&w, TIRED, "insufficient_funds", 7).await?;
    refused(&w, NEARLY, "insufficient_funds", 7).await?;
    w.bill().await?;
    w.debits_arrive().await?;
    for day in ["2031-04-10", "2031-04-18"] {
        w.until(day, true).await?;
        staff_charge(&w, TIRED, PRICE).await?;
        staff_charge(&w, NEARLY, PRICE).await?;
    }
    w.until("2031-04-20", true).await?;
    w.bank(Event::Chargeback { payment: w.last_taken(DISPUTED).await?, reason: "fraudulent".into() }).await?;
    w.deliver().await?;
    rents_and_is_charged(&mut w, RETURNED).await?;
    w.until("2031-04-22", true).await?;
    w.debits_arrive().await?;
    staff_charge(&w, TIRED, PRICE).await?;
    staff_charge(&w, NEARLY, PRICE).await?;
    w.until("2031-04-26", true).await?;
    staff_charge(&w, TIRED, PRICE).await?;
    rents_and_is_charged(&mut w, REVOKED).await?;
    w.until("2031-04-28", true).await?;
    refused(&w, THIS_MORNING, "insufficient_funds", 2).await?;
    rents_and_is_charged(&mut w, THIS_MORNING).await?;
    w.until("2031-04-29", true).await?;
    w.bank(Event::DebitFails { payment: w.last_taken(REVOKED).await?, code: "debit_not_authorized".into() }).await?;
    w.deliver().await?;
    w.debit_returns(&w.last_taken(RETURNED).await?).await?;
    w.until("2031-05-01", true).await?;

    // The story says nothing when the past is not the one it tells of.
    let month_ago = w.now()? - chrono::TimeDelta::days(30);
    let refusals = async |n: usize| anyhow::Ok(w.asked_since(n, month_ago).await?.iter().filter(|c| c.state == State::Refused).count());
    let past = [refusals(STOLEN).await?, refusals(REVOKED).await?, refusals(TIRED).await?, refusals(THIS_MORNING).await?, refusals(NEARLY).await?];
    ensure!(past[1..] == [1, 6, 2, 5], "before the update they were refused {past:?} times");
    let last = w.asked_since(THIS_MORNING, month_ago).await?.pop().context("nobody asked")?;
    ensure!(last.at.date_naive() == w.today()?, "no step tried the card this morning");
    Ok(w)
}

#[tokio::test]
async fn whoever_was_blocked_before_an_update_is_not_charged_after_it() -> Result<()> {
    let mut w = a_club_with_a_past().await?;
    w.update().await?;
    let updated = w.now()?;
    for (n, amount) in [(STOLEN, PRICE), (REVOKED, LOCKER), (TIRED, PRICE)] {
        staff_may_not(&w, n, amount).await?;
    }
    w.bill().await?;
    let month = |state| vec![(state, PRICE)];
    let said = async |n: usize| w.ended_since(n, updated).await;
    assert_eq!(said(HEALTHY).await?, month(State::Taken), "a card that nothing is wrong with is charged once");
    assert_eq!(said(NEARLY).await?, month(State::Refused), "one more try was allowed");
    for n in [STOLEN, REVOKED, TIRED, THIS_MORNING, DISPUTED, RETURNED] {
        assert_eq!(said(n).await?, [], "member {n} may not be charged on the day of the update");
    }
    staff_may_not(&w, NEARLY, PRICE).await?;
    w.holds().await?;

    w.days(1).await?;
    assert_eq!(w.ended_since(THIS_MORNING, updated).await?, month(State::Taken), "the card that was tried on that morning is charged a day later");
    for n in [STOLEN, REVOKED, TIRED, DISPUTED, RETURNED, NEARLY] {
        let why = w.why_held(n).await.with_context(|| format!("member {n} is held"))?;
        ensure!(!why.is_empty() && !w.lists_with(n).await?.is_empty(), "member {n} is held, and no list says why");
    }

    // One of them pays on a page, and the bank decides for the club in the dispute.
    let link = w.link_to_pay(TIRED, "card", Habits::default()).await?;
    let page = w.page_behind(&link).await?;
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page takes no other card");
    w.comes_back(&link).await?;
    w.deliver().await?;
    assert_eq!(w.owes(TIRED).await?, 0, "what was paid on the page is not all they owed");
    w.bank(Event::DisputeWon { payment: w.last_taken(DISPUTED).await? }).await?;
    w.deliver().await?;
    w.days(10).await?;
    for n in [STOLEN, REVOKED, TIRED, RETURNED] {
        assert_eq!(w.ended_since(n, updated).await?, [], "nobody let member {n} go, and they were charged");
    }
    assert_eq!(w.ended_since(NEARLY, updated).await?, month(State::Refused), "a card that rests was tried again");
    assert_eq!(w.ended_since(HEALTHY, updated).await?, month(State::Taken), "a healthy card was charged twice");
    assert_eq!(w.owes(DISPUTED).await?, 0, "the dispute was won, and the new month was never charged");

    // Then people let the others go, each in their own way.
    for n in [STOLEN, NEARLY] {
        w.new_card(n).await?;
        staff_charge(&w, n, w.owes(n).await?).await?;
    }
    for n in [REVOKED, RETURNED] {
        w.lets_go_on(n).await?;
    }
    w.days(1).await?;
    w.debits_arrive().await?;
    w.days(8).await?;
    w.debits_arrive().await?;
    for n in [REVOKED, RETURNED] {
        let taken: i64 = w.asked_since(n, updated).await?.iter().map(|c| c.amount).sum();
        assert_eq!(taken, PRICE + LOCKER, "member {n} was let go, and what they owe was not charged once");
    }
    all_is_paid(w, 8).await
}

/// The release from before cannot charge anybody for this club, and no list of its own says who does.
#[tokio::test]
async fn a_club_that_was_brought_over_before_an_update_is_billed_by_one_side() -> Result<()> {
    let mut w = World::open_brought_over(vec![Member::card(), Member::card(), Member::debit()]).await?;
    w.is_updated_and_begins_to_move().await?;
    for n in 0..3 {
        w.harbor_tries_to_charge(n).await?;
    }
    w.until("2031-04-02", true).await?;
    w.old_run().await?;
    w.deliver().await?;
    w.follow().await?;
    w.harbor_tries_to_charge(0).await?;
    w.holds().await?;
    w.hand_over(None, Stop::Really).await?;
    w.until("2031-05-02", true).await?;
    w.old_run().await?;
    w.harbor_run().await?;
    w.proven().await
}

#[tokio::test]
async fn an_update_goes_on_after_the_power_was_cut_anywhere() -> Result<()> {
    let mut w = World::open_under_the_older(vec![Member::card(), Member::card()]).await?;
    refused(&w, 1, "stolen_card", 1).await?;
    w.bill().await?;
    w.until("2031-03-31", true).await?;
    let cuts = w.update_through_power_cuts().await?;
    ensure!(cuts >= 5, "the power went only {cuts} times, so there was no day in the middle");
    let updated = w.now()?;
    assert_eq!(w.today()?.to_string(), "2031-04-01", "a day went by in the middle of the update");
    w.bill().await?;
    assert_eq!(w.ended_since(0, updated).await?, [(State::Taken, PRICE)]);
    assert_eq!(w.ended_since(1, updated).await?, [], "a stolen card was charged after half an update");
    w.why_held(1).await?;
    w.new_card(1).await?;
    staff_charge(&w, 1, 2 * PRICE).await?;
    all_is_paid(w, 2).await
}

/// One of the two servers is not updated yet, and a step it takes in that night is refused. The run on
/// that day is made by the new release, for which it is one card and one day as well.
async fn the_other_server_writes_one_more(at_once: bool) -> Result<()> {
    let mut w = World::open_under_the_older(vec![Member::card(), Member::card()]).await?;
    w.bill().await?;
    w.until("2031-03-29", true).await?;
    refused(&w, 1, "insufficient_funds", 2).await?;
    rents_and_is_charged(&mut w, 1).await?;
    w.until("2031-03-31", true).await?;
    w.minutes(24 * 60)?;
    let morning = w.now()?;
    w.one_is_updated_while_the_other_works(at_once).await?;
    ensure!(at_once || w.ended_since(1, morning).await? == [(State::Refused, LOCKER)], "the older server took no step, so this story shows nothing");
    w.the_older_stops().await?;
    w.another_starts().await?;
    w.bill().await?;
    let tries = w.ended_since(1, morning).await?;
    ensure!(tries.len() <= 1, "nobody asked for it, and one card was tried {} times on the day of the update: {tries:?}", tries.len());
    assert_eq!(w.ended_since(0, morning).await?, [(State::Taken, PRICE)]);
    w.days(9).await?;
    all_is_paid(w, 2).await
}

#[tokio::test]
async fn a_server_of_the_older_release_writes_one_more_refusal_beside_the_new_one() -> Result<()> {
    the_other_server_writes_one_more(false).await
}

#[tokio::test]
async fn a_server_of_the_older_release_writes_one_more_refusal_during_the_update() -> Result<()> {
    the_other_server_writes_one_more(true).await
}

/// The money is taken by then, so whoever pressed may not read that nothing happened.
#[tokio::test]
async fn an_update_between_a_charge_and_its_answer_loses_neither() -> Result<()> {
    let mut w = World::open_under_the_older(vec![Member::card(), Member::card()]).await?;
    w.bill().await?;
    w.until("2031-03-20", true).await?;
    w.rents_a_locker(1, LOCKER).await?;
    let from = w.now()?;
    let said = w.one_is_updated_before_the_provider_answers(1, LOCKER).await?;
    assert_eq!(w.ended_since(1, from).await?, [(State::Taken, LOCKER)]);
    ensure!(said.status < 300, "the money was taken, and staff were answered {}: {}", said.status, said.body);
    w.the_older_stops().await?;
    staff_may_not(&w, 1, LOCKER).await?;
    w.days(2).await?;
    staff_may_not(&w, 1, LOCKER).await?;
    assert_eq!(w.ended_since(1, from).await?, [(State::Taken, LOCKER)], "it was not taken once");
    all_is_paid(w, 2).await
}

/// Two servers, one of them updated. The older one is told no for the locker of the second member.
/// Nobody has read yet why.
async fn one_refusal_is_unread() -> Result<World> {
    let mut w = World::open_under_the_older(vec![Member::card(), Member::card()]).await?;
    w.bill().await?;
    w.until("2031-03-31", true).await?;
    w.rents_a_locker(1, LOCKER).await?;
    w.minutes(24 * 60)?;
    w.one_is_updated_while_the_other_works(false).await?;
    refused(&w, 1, "insufficient_funds", 1).await?;
    w.charge_at_the_older(1, LOCKER).await?;
    w.the_older_stops().await?;
    Ok(w)
}

#[tokio::test]
async fn a_bill_waits_until_an_earlier_refusal_is_read_and_is_then_charged_once() -> Result<()> {
    // One request wants to write down why, and hears no as well.
    causes("a request failed", 1)?;
    let mut w = one_refusal_is_unread().await?;
    // It is kept from being written down until the run is over, whoever wants to read it.
    w.refuses(Saving::Cause, 1).await?;
    let asked = w.now()?;
    w.bill().await?;
    assert_eq!(w.ended_since(0, asked).await?, [(State::Taken, PRICE)]);
    assert_eq!(w.ended_since(1, asked).await?, [], "the card was charged before anybody read why it was refused");
    ensure!(!w.lists_with(1).await?.is_empty(), "the bill waits, and nobody is told");
    w.refuses_nothing().await?;
    w.days(1).await?;
    assert_eq!(w.ended_since(1, asked).await?, [(State::Taken, PRICE)], "it was read, and the bill was not charged by itself");
    w.days(9).await?;
    assert_eq!(w.ended_since(1, asked).await?, [(State::Taken, PRICE), (State::Taken, LOCKER)], "the month and the locker, each once");
    all_is_paid(w, 2).await
}

/// The account was only empty, and staff tried it. Once that is read, it does not stand in the way of the
/// run on the same day.
#[tokio::test]
async fn a_refusal_that_was_read_before_the_run_holds_up_nothing() -> Result<()> {
    let mut w = one_refusal_is_unread().await?;
    let asked = w.now()?;
    w.command(&["migrate"]).await?;
    w.bill().await?;
    for n in [0, 1] {
        assert_eq!(w.ended_since(n, asked).await?, [(State::Taken, PRICE)], "member {n} was not charged for the month once");
    }
    w.days(9).await?;
    assert_eq!(w.ended_since(1, asked).await?, [(State::Taken, PRICE), (State::Taken, LOCKER)], "the month and the locker, each once");
    all_is_paid(w, 2).await
}

/// Only the server of the release from before hears that a payment is disputed, and it knows of no card that has to wait.
#[tokio::test]
async fn a_dispute_that_only_the_older_server_heard_of_holds_the_card() -> Result<()> {
    let mut w = World::open_under_the_older(vec![Member::card(), Member::card()]).await?;
    w.bill().await?;
    w.until("2031-03-31", true).await?;
    w.minutes(24 * 60)?;
    w.one_is_updated_while_the_other_works(false).await?;
    w.bank(Event::Chargeback { payment: w.last_taken(1).await?, reason: "fraudulent".into() }).await?;
    w.bar(1, "the member disputed a charge on it")?;
    // The notices still go to the older one.
    w.deliver().await?;
    w.the_older_stops().await?;
    let asked = w.now()?;
    w.bill().await?;
    assert_eq!(w.ended_since(0, asked).await?, [(State::Taken, PRICE)], "the other member has nothing to do with it");
    assert_eq!(w.ended_since(1, asked).await?, [], "the card was charged although a payment with it is disputed");
    ensure!(!w.lists_with(1).await?.is_empty(), "April waits, and nobody is told");
    w.days(8).await?;
    w.proven().await
}

/// Something is wrong with what was written down for one member, so it can never be read.
#[tokio::test]
async fn a_refusal_that_cannot_be_read_holds_up_nobody_else() -> Result<()> {
    causes("a request failed", 6)?;
    // The server says it once, and every command and night again.
    causes("could not be read", 19)?;
    causes("what=\"earlier payments that failed\"", 5)?;
    let mut w = one_refusal_is_unread().await?;
    w.refuses(Saving::Cause, 1).await?;
    // Each night says it, and sets off the alarm for this part of the work and no other.
    w.grumbles = &["could not be read", "what=\"earlier payments that failed\""];
    w.another_starts().await?;
    let asked = w.now()?;
    // Their month is only paid when the rest of the night's work goes on after what cannot be read.
    refused(&w, 0, "insufficient_funds", 1).await?;
    w.bill().await?;
    w.days(5).await?;
    assert_eq!(w.ended_since(0, asked).await?, [(State::Refused, PRICE), (State::Taken, PRICE)], "somebody else was held up");
    assert_eq!(w.ended_since(1, asked).await?, [], "the card was charged although nobody could read why it was refused");
    staff_may_not(&w, 1, PRICE).await?;
    w.why_held(1).await?;
    w.holds().await?;
    w.refuses_nothing().await?;
    w.grumbles = &[];
    w.days(9).await?;
    let taken: i64 = w.asked_since(1, asked).await?.iter().filter(|c| c.state == State::Taken).map(|c| c.amount).sum();
    assert_eq!(taken, PRICE + LOCKER, "it can be read now, and what they owe was not charged once");
    all_is_paid(w, 2).await
}

/// The release from before runs for some days on the database of the new one. It bills a month, a card
/// is refused and a debit comes back, and it does not know why the database lets it save no charge for
/// the stolen card. Then the update comes again.
#[tokio::test]
async fn an_update_that_was_taken_back_comes_again() -> Result<()> {
    const EMPTY: usize = 1;
    const BACK: usize = 2;
    const STOLEN: usize = 3;
    let mut w = World::open_under_the_older(vec![Member::card(), Member::card(), Member::debit(), Member::card()]).await?;
    w.bill().await?;
    w.debits_arrive().await?;
    w.update().await?;
    w.until("2031-04-01", true).await?;
    refused(&w, STOLEN, "stolen_card", 1).await?;
    w.bill().await?;
    w.debits_arrive().await?;
    w.until("2031-04-28", true).await?;

    w.take_back().await?;
    let back = w.now()?;
    w.until("2031-05-01", true).await?;
    refused(&w, EMPTY, "insufficient_funds", 1).await?;
    let run = w.bill().await?;
    assert_eq!(w.run_in(&run, &["done"]).await?["state"], "done", "the run did not go on for the others");
    assert_eq!(w.ended_since(HEALTHY, back).await?, [(State::Taken, PRICE)]);
    assert_eq!(w.ended_since(EMPTY, back).await?, [(State::Refused, PRICE)]);
    assert_eq!(w.ended_since(BACK, back).await?, [(State::Pending, PRICE)]);
    assert_eq!(w.ended_since(STOLEN, back).await?, [], "nothing was saved for the stolen card, and it was charged");
    w.until("2031-05-02", true).await?;
    w.debits_arrive().await?;
    w.until("2031-05-04", true).await?;
    w.debit_returns(&w.last_taken(BACK).await?).await?;
    w.until("2031-05-06", true).await?;
    assert_eq!(w.ended_since(EMPTY, back).await?, [(State::Refused, PRICE)]);
    assert_eq!(w.ended_since(BACK, back).await?, [(State::Taken, PRICE)], "the debit that came back was sent again");
    assert_eq!(w.ended_since(STOLEN, back).await?, [], "nothing was saved for the stolen card, and it was charged");

    w.update().await?;
    w.holds().await?;
    w.days(1).await?;
    w.why_held(BACK).await.context("the debit came back")?;
    w.why_held(STOLEN).await.context("the card was stolen")?;
    let again = w.now()?;
    w.days(3).await?;
    assert_eq!(w.ended_since(EMPTY, again).await?, [(State::Taken, PRICE)], "a card that was only empty is tried again once, by the next step");
    assert_eq!(w.ended_since(BACK, again).await?, [], "the debit was sent again before anybody looked");
    w.lets_go_on(BACK).await?;
    w.new_card(STOLEN).await?;
    staff_charge(&w, STOLEN, 2 * PRICE).await?;
    w.days(1).await?;
    w.debits_arrive().await?;
    w.days(8).await?;
    assert_eq!(w.ended_since(BACK, again).await?, [(State::Taken, PRICE)], "the debit was let go, and it was not sent once");
    assert_eq!(w.ended_since(HEALTHY, back).await?, [(State::Taken, PRICE)], "somebody whose card works was charged twice");
    all_is_paid(w, 4).await
}

/// The database saves no charge for one member and does not say why. No rule of Harbor's is behind it, so
/// nothing in the program expects it. It charges nothing, somebody is told, and once it is over they are
/// charged once.
#[tokio::test]
async fn a_charge_that_was_not_saved_is_never_sent_and_does_not_vanish() -> Result<()> {
    // The run and staff, and then the nights.
    causes("the database saved no payment and did not say why", 16)?;
    let mut w = World::open(vec![Member::card(), Member::card()]).await?;
    w.bill().await?;
    w.until("2031-04-01", true).await?;
    w.vanishes(Saving::Charge, 1).await?;
    // Harbor says so in its log each time, which is right for as long as this goes on.
    w.grumbles = &["the database saved no payment and did not say why"];
    let from = w.now()?;
    let run = w.bill().await?;
    assert_eq!(w.ended_since(1, from).await?, [], "nothing was saved, and the card was charged");
    assert_eq!(w.ended_since(0, from).await?, [(State::Taken, PRICE)]);
    staff_may_not(&w, 1, PRICE).await?;
    w.days(10).await?;
    assert_eq!(w.ended_since(1, from).await?, [], "nothing was saved, and the card was charged");
    ensure!(!w.lists_with(1).await?.is_empty(), "their month is not paid, and they are on no list");
    let (note, debt) = (w.note_of(&run, 1).await?, w.debt(1).await?);
    let read = [note, json!([debt["cannot_charge"], debt["last_text"]]).to_string()];
    w.refuses_nothing().await?;
    w.grumbles = &[];
    w.days(9).await?;
    assert_eq!(w.ended_since(1, from).await?, [(State::Taken, PRICE)], "nothing is in the way any more, and they were not charged once");
    all_is_paid(w, 2).await?;
    // Said last, so that wrong words do not hide what became of the money.
    for said in read {
        ensure!(!said.contains("on its way"), "they were charged once in the end, but for ten days nothing was on its way, and staff read: {said}");
    }
    Ok(())
}

/// The proxy leads to the stand-in and nowhere else, or a story of an older release would mean nothing.
#[tokio::test]
async fn the_older_release_pays_through_the_stand_in() -> Result<()> {
    let mut w = World::open_under_the_older(vec![Member::card()]).await?;
    w.bill().await?;
    let book = w.book().await?;
    ensure!(book.charges.len() == 1 && book.charges[0].token == token(0) && book.misuse.is_empty(), "the provider has {book:?}");
    all_is_paid(w, 1).await
}
