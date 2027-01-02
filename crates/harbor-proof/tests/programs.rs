//! A place in a program is billed once, at the price that was shown. When it ends, nothing of its bill is charged by itself until
//! somebody has decided what happens to the money, and then exactly what they decided is.

use anyhow::{Context, Result, ensure};
use chrono::Datelike;
use harbor_proof::bank::{Event, Next};
use harbor_proof::person::Press;
use harbor_proof::programs::Place;
use harbor_proof::world::{Member, PRICE, World};
use serde_json::json;

const PLACE: i64 = 40_000;
/// Long enough for every step the club takes about a debt by itself.
const ALL_STEPS: u32 = 12;

/// Members whose month is billed and paid, and a program with room for all of them.
async fn a_club(members: Vec<Member>) -> Result<(World, String)> {
    let room = members.len() + 2;
    let mut w = World::open(members).await?;
    w.bill().await?;
    w.deliver().await?;
    let program = w.a_program(PLACE, room).await?;
    Ok((w, program))
}

async fn until_april(w: &mut World) -> Result<()> {
    while w.today()?.month() < 4 {
        w.days(1).await?;
    }
    Ok(())
}

/// Many days go by after a place ended, and the provider is not asked for anything more.
async fn nothing_is_asked_for(w: &mut World, place: &Place) -> Result<()> {
    let (asked, came) = (w.times_asked(place.n).await?, w.took(place.n).await?);
    w.days(ALL_STEPS).await?;
    let now = (w.times_asked(place.n).await?, w.took(place.n).await?);
    ensure!(now == (asked, came), "CHARGED FOR AN ENDED PLACE: nobody has decided about the money, and {asked} charges of {came} became {now:?}");
    w.is_undecided(place).await?;
    w.holds().await
}

/// Somebody decided. What is left of the bill is asked for once, and days later still only once.
async fn is_paid_to_the_end(w: &mut World, n: usize, amount: i64) -> Result<()> {
    for _ in 0..2 {
        w.days(ALL_STEPS).await?;
        let came = w.took(n).await?;
        ensure!(came == amount, "somebody decided about the bill, so {amount} is owed in all, and {came} came in");
    }
    w.rest().await
}

#[tokio::test]
async fn a_place_is_billed_and_charged_once_however_often_the_button_is_pressed() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let what = w.would_enroll(&program, 0).await?;
    let (first, again, other) =
        tokio::join!(w.enrolls(&program, "one-press", &what), w.enrolls(&program, "one-press", &what), w.enrolls(&program, "another", &what));
    let all = [first?, again?, other?];
    let bills: Vec<_> = all.iter().filter(|s| s.status < 300).map(|s| s.body["place"]["invoice_id"].clone()).collect();
    ensure!(!bills.is_empty() && bills.iter().all(|b| *b == bills[0]), "one place was sold more than once: {bills:?}");
    ensure!(all.iter().all(|s| s.status < 500), "a second press ended in an error: {:?}", all.iter().map(|s| (s.status, s.body.clone())).collect::<Vec<_>>());
    let sold = all.iter().find(|s| s.status < 300).context("nobody got the place")?.body.clone();
    w.has_a_place(0, PLACE, &sold)?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE).await?;
    w.proven().await
}

#[tokio::test]
async fn the_last_place_is_sold_to_one_of_two() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    w.bill().await?;
    let program = w.a_program(PLACE, 1).await?;
    let (one, two) = (w.would_enroll(&program, 0).await?, w.would_enroll(&program, 1).await?);
    let (one, two) = tokio::join!(w.enrolls(&program, "one", &one), w.enrolls(&program, "two", &two));
    let said = [one?, two?];
    let got: Vec<usize> = (0..2).filter(|n| said[*n].status < 300).collect();
    ensure!(got.len() == 1, "there was one place, and it was sold to {got:?}");
    ensure!(said[1 - got[0]].status == 409, "whoever came too late was told {} {}", said[1 - got[0]].status, said[1 - got[0]].body);
    w.has_a_place(got[0], PLACE, &said[got[0]].body)?;
    is_paid_to_the_end(&mut w, got[0], PRICE + PLACE).await?;
    ensure!(w.took(1 - got[0]).await? == PRICE, "somebody without a place paid for one");
    w.proven().await
}

/// The price goes up between the page and the press. Nobody is billed at a price that they did not see.
#[tokio::test]
async fn a_place_is_never_billed_at_a_price_nobody_saw() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let what = w.would_enroll(&program, 0).await?;
    w.costs(&program, 2 * PLACE).await?;
    let said = w.enrolls(&program, "seen before", &what).await?;
    ensure!(said.status == 409 && said.body["type"] == "price_changed", "the price has changed, and the press was answered {} {}", said.status, said.body);
    ensure!(w.owes(0).await? == 0, "nobody was enrolled, and {} is owed", w.owes(0).await?);
    w.gets_a_place(&program, 0, 2 * PLACE).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + 2 * PLACE).await?;
    w.proven().await
}

/// The next month is billed while the bill waits. The run takes the month and nothing of the place.
#[tokio::test]
async fn an_ended_place_waits_through_the_next_month_and_is_charged_once_when_the_bill_is_kept() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card(); 2]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    w.ends_the_place(&place).await?;
    nothing_is_asked_for(&mut w, &place).await?;
    until_april(&mut w).await?;
    w.bill().await?;
    ensure!(w.took(0).await? == 2 * PRICE, "CHARGED FOR AN ENDED PLACE: two months are {}, and {} came in", 2 * PRICE, w.took(0).await?);
    nothing_is_asked_for(&mut w, &place).await?;
    w.keeps_the_bill(&place).await?;
    is_paid_to_the_end(&mut w, 0, 2 * PRICE + PLACE).await?;
    w.proven().await
}

#[tokio::test]
async fn only_the_rest_is_charged_when_an_amount_was_taken_off() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    w.ends_the_place(&place).await?;
    nothing_is_asked_for(&mut w, &place).await?;
    w.wants_to_take_off(&place, 25_000).await?.done()?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE - 25_000).await?;
    w.proven().await
}

/// The card was refused, so Harbor would try again on other days. The place ends before that.
#[tokio::test]
async fn a_refused_card_is_not_tried_again_after_the_place_ended() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    let before = w.times_asked(0).await?;
    for _ in 0..ALL_STEPS {
        if w.times_asked(0).await? > before {
            break;
        }
        w.days(1).await?;
    }
    ensure!(w.times_asked(0).await? == before + 1 && w.took(0).await? == PRICE, "the card was not refused once, so this story shows nothing");
    w.ends_the_place(&place).await?;
    nothing_is_asked_for(&mut w, &place).await?;
    ensure!(w.has_no_debt(0).await?, "nobody has decided about the money, and the member is treated as somebody who does not pay");
    w.keeps_the_bill(&place).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE).await?;
    w.proven().await
}

#[tokio::test]
async fn the_parts_still_to_come_wait_when_the_place_ended() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    w.is_paid_in_parts(&place, &[(1, 10_000), (6, 10_000), (11, 20_000)]).await?;
    w.days(3).await?;
    ensure!(w.took(0).await? == PRICE + 10_000, "the first part is due, and {} came in", w.took(0).await?);
    w.ends_the_place(&place).await?;
    nothing_is_asked_for(&mut w, &place).await?;
    w.wants_to_take_off(&place, 15_000).await?.done()?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE - 15_000).await?;
    w.proven().await
}

/// The request has left and nobody can call it back. It is paid once, and that is all.
#[tokio::test]
async fn a_place_that_ends_while_its_charge_is_out_is_paid_once() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    w.a_charge_leaves_in_the_night(0, ALL_STEPS, w.ends_the_place(&place)).await?;
    w.days(2).await?;
    ensure!(w.took(0).await? == PRICE + PLACE, "the charge was out, and {} came in", w.took(0).await?);
    nothing_is_asked_for(&mut w, &place).await?;
    w.keeps_the_bill(&place).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE).await?;
    w.proven().await
}

/// A request got lost on its way, so Harbor would send it again. The place ends before that.
#[tokio::test]
async fn a_lost_charge_is_not_sent_again_after_the_place_ended() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    w.charges_are_lost(0, true).await?;
    let before = w.payments(0).await?.len();
    for _ in 0..ALL_STEPS {
        if w.payments(0).await?.len() > before {
            break;
        }
        w.nights_without_word(1).await?;
    }
    let lost = w.payments(0).await?;
    ensure!(lost.len() == before + 1, "Harbor did not ask for the place, so this story shows nothing: {lost:?}");
    ensure!(w.is_open(lost.last().and_then(|p| p["id"].as_str()).unwrap_or_default()).await?, "Harbor says how a lost charge ended: {:?}", lost.last());
    w.ends_the_place(&place).await?;
    w.charges_are_lost(0, false).await?;
    // Only on the day it was asked for would Harbor send it again.
    w.an_hour_goes_by().await?;
    ensure!(w.took(0).await? == PRICE, "CHARGED FOR AN ENDED PLACE: {} came in", w.took(0).await?);
    nothing_is_asked_for(&mut w, &place).await?;
    ensure!(w.took(0).await? == PRICE, "CHARGED FOR AN ENDED PLACE: {} came in", w.took(0).await?);
    w.proven().await
}

/// A debit is under way when the place ends, and days later the bank sends it back.
#[tokio::test]
async fn a_debit_that_comes_back_after_the_place_ended_is_not_tried_again() -> Result<()> {
    let mut w = World::open(vec![Member::debit()]).await?;
    w.bill().await?;
    let month = w.last_taken(0).await?;
    w.bank(Event::Settle { payment: month.clone() }).await?;
    w.days(1).await?;
    let program = w.a_program(PLACE, 3).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    for _ in 0..ALL_STEPS {
        if w.last_taken(0).await? != month {
            break;
        }
        w.days(1).await?;
    }
    let debit = w.last_taken(0).await?;
    ensure!(debit != month, "Harbor did not ask for the place, so this story shows nothing");
    w.ends_the_place(&place).await?;
    w.bank(Event::Settle { payment: debit.clone() }).await?;
    w.days(1).await?;
    w.bank(Event::CaptureFailed { payment: debit }).await?;
    w.deliver().await?;
    nothing_is_asked_for(&mut w, &place).await?;
    ensure!(w.took(0).await? == PRICE, "CHARGED FOR AN ENDED PLACE: {} came in", w.took(0).await?);
    w.proven().await
}

/// Somebody gives the money back before anybody decided about the bill. It is open again, and the card is left alone.
#[tokio::test]
async fn money_that_was_given_back_for_an_ended_place_is_not_taken_again() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    w.days(ALL_STEPS).await?;
    ensure!(w.took(0).await? == PRICE + PLACE, "the place is not paid, so this story shows nothing");
    w.ends_the_place(&place).await?;
    let paid = w.payments(0).await?.iter().find(|p| p["taken_minor"] == PLACE).and_then(|p| p["id"].as_str()).context("nobody paid for the place")?.to_string();
    ensure!(w.refund(0, &paid, true).await?, "the money could not be given back");
    w.deliver().await?;
    nothing_is_asked_for(&mut w, &place).await?;
    w.wants_to_take_off(&place, PLACE).await?.done()?;
    w.rest().await?;
    ensure!(w.owes(0).await? == 0, "all of it was taken off, and {} is owed", w.owes(0).await?);
    w.proven().await
}

/// One has paid, one was refused and one has not been asked yet when the whole program is called off.
#[tokio::test]
async fn nobody_is_charged_after_a_program_was_called_off() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card(); 3]).await?;
    let mut places = vec![w.gets_a_place(&program, 0, PLACE).await?];
    w.next(1, vec![Next::Refuse("12".into())]).await?;
    places.push(w.gets_a_place(&program, 1, PLACE).await?);
    w.days(3).await?;
    places.push(w.gets_a_place(&program, 2, PLACE).await?);
    w.calls_off(&program).await?;
    let mut before = Vec::new();
    for p in &places {
        w.is_undecided(p).await?;
        before.push((w.times_asked(p.n).await?, w.took(p.n).await?));
    }
    w.days(ALL_STEPS).await?;
    for (p, before) in places.iter().zip(before) {
        let now = (w.times_asked(p.n).await?, w.took(p.n).await?);
        ensure!(now == before, "CHARGED FOR AN ENDED PLACE: the program was called off, and {before:?} of Ada{} became {now:?}", p.n);
        w.is_undecided(p).await?;
    }
    w.rest().await?;
    w.proven().await
}

/// One keeps the bill and another takes a part off in the same moment. What came off is off, and the rest is paid once.
#[tokio::test]
async fn two_who_decide_at_once_leave_one_amount() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    w.ends_the_place(&place).await?;
    let keep = Press::new(format!("/v1/invoices/{}/keep", place.bill), json!({}));
    let (who, also) = (w.sign_in().await?, w.sign_in().await?);
    let again = Press::new(format!("/v1/invoices/{}/keep", place.bill), json!({}));
    let (one, two) = tokio::join!(w.press(&who, &keep), w.press(&also, &again));
    let mut said = [one?.status, two?.status];
    said.sort_unstable();
    ensure!(said == [200, 409], "two kept one bill at once, and were told {said:?}");
    w.wants_to_take_off(&place, 10_000).await?.done()?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE - 10_000).await?;
    w.proven().await
}

/// Staff may take the money while nobody decided about the rest, and a program with a key may neither sell nor decide.
#[tokio::test]
async fn a_person_can_take_money_for_an_ended_place_and_a_key_decides_nothing() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card(); 2]).await?;
    let place = w.gets_a_place(&program, 0, PLACE).await?;
    w.ends_the_place(&place).await?;
    let key = w.key(&["billing.read", "billing.write", "bookings.write", "schedule.read", "people.read"]).await?;
    let sale = w.would_enroll(&program, 1).await?;
    for press in [
        Press::new(format!("/v1/programs/{program}/enrolments"), sale),
        Press::new(format!("/v1/invoices/{}/keep", place.bill), json!({})),
        Press::new(format!("/v1/invoices/{}/credit", place.bill), json!({ "amount_minor": 1_000, "reason": "They left early" })),
    ] {
        w.refused_to_a_key(&key, &press).await?;
    }
    w.is_undecided(&place).await?;
    w.charge(0, 5_000, Some(&place.bill)).await?.done()?;
    ensure!(w.took(0).await? == PRICE + 5_000, "staff charged 5000, and {} came in", w.took(0).await?);
    nothing_is_asked_for(&mut w, &place).await?;
    w.keeps_the_bill(&place).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE).await?;
    ensure!(w.took(1).await? == PRICE, "somebody without a place paid for one");
    w.proven().await
}

/// The usual case: a child takes part and a parent pays. The child leaves, and later the parent gets the money back.
#[tokio::test]
async fn a_parent_pays_once_for_a_child_and_gets_the_money_back_on_their_own_card() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let child = w.a_child_of(0, "Ben").await?;
    ensure!(w.is_proposed_to_pay_for(&program, 0, &child).await?, "a child would pay for itself while a parent with a card may");
    let place = w.pays_for_a_place(&program, 0, &child, PLACE).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE).await?;
    w.ends_the_place(&place).await?;
    let paid = w.payments(0).await?.iter().find(|p| p["taken_minor"] == PLACE).and_then(|p| p["id"].as_str()).context("nobody paid for the place")?.to_string();
    ensure!(w.refund(0, &paid, true).await?, "the money could not be given back");
    w.deliver().await?;
    ensure!(w.went_back_to(0).await? == PLACE, "the parent paid {PLACE}, and {} went back to their card", w.went_back_to(0).await?);
    nothing_is_asked_for(&mut w, &place).await?;
    w.wants_to_take_off(&place, PLACE).await?.done()?;
    w.rest().await?;
    let stands = w.stands(0).await?;
    ensure!((stands.owes, stands.credit) == (0, 0), "all of it went back to the card and was taken off, and the parent stands at {stands:?}");
    ensure!(!w.has_an_account(&child).await?, "Harbor made an account for a child who pays nothing");
    w.proven().await
}

/// The child leaves before the parent was charged. Nothing is taken until somebody decides, and then only what they decided.
#[tokio::test]
async fn a_parent_is_not_charged_after_the_child_left_until_somebody_decides() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let child = w.a_child_of(0, "Ben").await?;
    let place = w.pays_for_a_place(&program, 0, &child, PLACE).await?;
    w.ends_the_place(&place).await?;
    nothing_is_asked_for(&mut w, &place).await?;
    w.wants_to_take_off(&place, 10_000).await?.done()?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE - 10_000).await?;
    w.proven().await
}

/// The one who takes part has a card too. It is never asked, and nothing that comes back goes there.
#[tokio::test]
async fn the_card_of_whoever_takes_part_is_left_alone_when_another_pays() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card(); 2]).await?;
    let other = w.may_pay_for_member(0, 1).await?;
    let place = w.pays_for_a_place(&program, 0, &other, PLACE).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE).await?;
    w.ends_the_place(&place).await?;
    let paid = w.payments(0).await?.iter().find(|p| p["taken_minor"] == PLACE).and_then(|p| p["id"].as_str()).context("nobody paid for the place")?.to_string();
    ensure!(w.refund(0, &paid, true).await?, "the money could not be given back");
    w.deliver().await?;
    nothing_is_asked_for(&mut w, &place).await?;
    ensure!((w.went_back_to(0).await?, w.went_back_to(1).await?) == (PLACE, 0), "the money went back to somebody who had not paid");
    let stands = w.stands(1).await?;
    ensure!((w.took(1).await?, stands.owes, stands.credit) == (PRICE, 0, 0), "somebody else pays for their place, and they stand at {stands:?}");
    w.proven().await
}

/// Both are enrolled in one moment, for the same amount and from the same card. One leaves, and the other's place is paid.
#[tokio::test]
async fn two_children_of_one_parent_are_two_places() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let (ben, eve) = (w.a_child_of(0, "Ben").await?, w.a_child_of(0, "Eve").await?);
    let (one, two) = (w.would_pay_for(&program, 0, &ben).await?, w.would_pay_for(&program, 0, &eve).await?);
    let (one, two) = tokio::join!(w.enrolls(&program, "ben", &one), w.enrolls(&program, "eve", &two));
    let (first, second) = (w.has_a_place(0, PLACE, &one?.done()?)?, w.has_a_place(0, PLACE, &two?.done()?)?);
    ensure!(first.bill != second.bill && first.enrolment != second.enrolment, "two children were taken for one");
    w.is_billed_to(&first, &ben).await?;
    w.is_billed_to(&second, &eve).await?;
    w.ends_the_place(&first).await?;
    w.days(ALL_STEPS).await?;
    let came = w.took(0).await?;
    ensure!(came == PRICE + PLACE, "one child left and one takes part, so {} is to be paid by now, and {came} came in", PRICE + PLACE);
    let open = w.get(&format!("/v1/invoices/{}", second.bill)).await?["open_minor"].clone();
    ensure!(open == 0, "the parent paid for the child who takes part, and {open} of that bill is open");
    nothing_is_asked_for(&mut w, &first).await?;
    w.keeps_the_bill(&first).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + 2 * PLACE).await?;
    w.proven().await
}

/// The tax comes on top. It waits with the price, and is charged once with it.
#[tokio::test]
async fn the_tax_on_a_place_waits_with_its_price() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card()]).await?;
    let child = w.a_child_of(0, "Ben").await?;
    let whole = w.costs_with_a_tax(&program, PLACE, 88_750).await?;
    let place = w.pays_for_a_place(&program, 0, &child, whole).await?;
    w.ends_the_place(&place).await?;
    nothing_is_asked_for(&mut w, &place).await?;
    w.keeps_the_bill(&place).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + whole).await?;
    w.proven().await
}

/// Staff ask for a week that is over, and Harbor refuses them for that reason. Nobody has a place or a bill because of it, and nobody
/// is charged, also not days later.
async fn is_refused_a_week_that_is_over(w: &mut World, program: &str, n: usize, what: &serde_json::Value) -> Result<()> {
    let before = w.has_of_a_program(n).await?;
    // A key that was used for something else would be refused for that reason.
    let key = format!("too late on {}", w.today()?);
    let said = w.enrolls(program, &key, what).await?;
    ensure!(said.status == 422, "a week that is over was asked for, and Harbor answered {}: {}", said.status, said.body);
    ensure!(said.body.to_string().contains("over") || said.body.to_string().contains("ended"), "the week is over, and Harbor refuses it with {}", said.body);
    w.days(ALL_STEPS).await?;
    let now = w.has_of_a_program(n).await?;
    ensure!(now == before, "a week that is over was refused, and the places, bills and charges went from {before:?} to {now:?}");
    Ok(())
}

/// The season goes on, and the first of its two weeks is over. Staff give a reason, which is good for what has begun and not for this.
#[tokio::test]
async fn nobody_gets_a_bill_for_a_week_that_is_over() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card(); 2]).await?;
    let (over, ..) = w.has_a_week(&program, "First week", 5, 4).await?;
    let (ahead, first, last) = w.has_a_week(&program, "Second week", 40, 4).await?;
    w.days(12).await?;
    let mut what = w.would_enroll_late(&program, 0, &[&over]).await?;
    is_refused_a_week_that_is_over(&mut w, &program, 0, &what).await?;
    // Nor when it is paid outside Harbor.
    what["outside"] = true.into();
    is_refused_a_week_that_is_over(&mut w, &program, 0, &what).await?;

    // With the other week it is one bill, for the days that are still ahead.
    let what = w.would_enroll_late(&program, 1, &[&over, &ahead]).await?;
    let said = w.enrolls(&program, "both weeks", &what).await?.done()?;
    let place = w.has_a_place(1, PLACE, &said)?;
    let (places, _, bills, _) = w.has_of_a_program(1).await?;
    ensure!((places, bills) == (1, 2), "one place and one bill besides the month are right, and there are {places} places and {bills} bills in all");
    is_paid_to_the_end(&mut w, 1, PRICE + PLACE).await?;
    let days = w.days_of(&place).await?;
    ensure!(days == (first, last), "only the week from {first} to {last} is ahead, and the bill is for {days:?}");
    w.proven().await
}

/// Everybody picks an afternoon, which has no days of its own, with the weeks. It neither makes a week that is over go on nor makes
/// the days of the other one longer.
#[tokio::test]
async fn a_part_without_days_changes_nothing_about_the_days_of_a_week() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card(); 2]).await?;
    let (over, ..) = w.has_a_week(&program, "First week", 5, 4).await?;
    let (ahead, first, last) = w.has_a_week(&program, "Second week", 40, 4).await?;
    let afternoon = w.has_a_part(&program, json!({ "name": "Afternoon", "choice": "Time of day" })).await?;
    w.days(12).await?;
    let what = w.would_enroll_late(&program, 0, &[&over, &afternoon]).await?;
    is_refused_a_week_that_is_over(&mut w, &program, 0, &what).await?;

    let what = w.would_enroll_late(&program, 1, &[&ahead, &afternoon]).await?;
    let said = w.enrolls(&program, "the second week", &what).await?.done()?;
    let place = w.has_a_place(1, PLACE, &said)?;
    is_paid_to_the_end(&mut w, 1, PRICE + PLACE).await?;
    let days = w.days_of(&place).await?;
    ensure!(days == (first, last), "the week goes from {first} to {last}, and the bill is for {days:?}");
    w.proven().await
}

/// They waited for a week that was full. Somebody gave it up in time, and staff offer the place when the week is over.
#[tokio::test]
async fn whoever_waited_gets_no_bill_for_a_week_that_is_over() -> Result<()> {
    let (mut w, program) = a_club(vec![Member::card(); 2]).await?;
    let (over, ..) = w.has_a_week(&program, "First week", 5, 1).await?;
    w.has_a_week(&program, "Second week", 40, 4).await?;
    let what = w.would_enroll_late(&program, 0, &[&over]).await?;
    let said = w.enrolls(&program, "the last one", &what).await?.done()?;
    let place = w.has_a_place(0, PLACE, &said)?;
    let mut what = w.would_enroll_late(&program, 1, &[&over]).await?;
    what["or_wait"] = true.into();
    let said = w.enrolls(&program, "waits", &what).await?.done()?;
    ensure!(said["state"] == "waiting", "the week is full, and Harbor says {said}");
    w.days(2).await?;
    w.ends_the_place(&place).await?;
    w.keeps_the_bill(&place).await?;
    w.days(10).await?;
    let what = w.would_enroll_late(&program, 1, &[&over]).await?;
    is_refused_a_week_that_is_over(&mut w, &program, 1, &what).await?;
    is_paid_to_the_end(&mut w, 0, PRICE + PLACE).await?;
    w.proven().await
}
