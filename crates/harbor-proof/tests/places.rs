//! Several clubs at one Harbor, and more than one currency.

use anyhow::{Context, Result, ensure};
use chrono::Datelike;
use harbor_proof::bank::Event;
use harbor_proof::payouts::{Beside, OfPayouts};
use harbor_proof::places::{Club, FIRST, Month, Places};
use harbor_proof::world::{PRICE, list};

/// Three clubs bill in the same moment. Two people pay at two or three of them, with a card for each. This says nothing
/// about one card at several clubs.
#[tokio::test]
async fn clubs_that_bill_at_once_take_each_month_once() -> Result<()> {
    let more = vec![Month::new(0, 1, "USD", 4_900), Month::new(0, 2, "USD", 5_900), Month::new(1, 1, "USD", 4_900), Month::new(2, 2, "USD", 5_900)];
    let p = Places::open(4, &[Club::new("Tidewater South", "USD"), Club::new("Tidewater East", "USD")], more).await?;
    let runs = [p.preview(0).await?, p.preview(1).await?, p.preview(2).await?];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.proven(&[0, 1, 2]).await
}

/// Clubs in three currencies, one of which has no cents, and somebody who pays in all of them.
#[tokio::test]
async fn each_club_takes_and_gives_back_in_its_currency() -> Result<()> {
    let more = vec![Month::new(0, 1, "CAD", 12_900), Month::new(0, 2, "JPY", 12_900), Month::new(1, 2, "JPY", 9_800)];
    let p = Places::open(2, &[Club::new("Harbourfront", "CAD"), Club::new("Bayside", "JPY")], more).await?;
    let runs = [p.preview(0).await?, p.preview(1).await?, p.preview(2).await?];
    for (club, run) in runs.iter().enumerate() {
        p.no_sum_is_mixed(run, club).await?;
    }
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.each_was_taken_once(&[0, 1, 2]).await?;
    p.w.payout().await?;
    p.payouts_are_right().await?;
    // The two at the first club, then the months in dollars of Canada and in yen.
    for month in [2, 3] {
        p.give_back(month).await?;
    }
    p.w.payout().await?;
    p.payouts_are_right().await?;
    p.proven(&[0, 1, 2]).await
}

/// Three clubs collect through one account at the provider, which pays out to all of them at once and keeps a fee that is about
/// no payment. Each notice comes twice. A key cannot say whose the fee is. A person can, once, and the next one goes there too.
#[tokio::test]
async fn each_club_has_its_own_part_of_a_payout() -> Result<()> {
    const FEE: i64 = 1_250;
    let more = vec![Month::new(0, 1, "USD", 4_900), Month::new(0, 2, "USD", 5_900), Month::new(1, 1, "USD", 4_900), Month::new(2, 2, "USD", 5_900)];
    let mut p = Places::open(4, &[Club::new("Tidewater South", "USD"), Club::new("Tidewater East", "USD")], more).await?;
    p.w.notices_come(2);
    let runs = [p.preview(0).await?, p.preview(1).await?, p.preview(2).await?];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.w.bank(Event::Payouts(OfPayouts::Beside { what: Beside::Fee, amount: -FEE, many: 1 })).await?;
    p.w.payout().await?;
    let lines = p.each_has_its_own_part(-FEE).await?;
    ensure!(lines.len() == 1, "one fee was taken, and these wait: {lines:?}");
    let press = p.goes_to(&lines[0], 1);
    let key = p.w.key(&["billing.read", "billing.write"]).await?;
    p.w.refused_to_a_key(&key, &press).await?;
    let who = p.w.sign_in().await?;
    p.w.press(&who, &press).await?.done()?;
    let again = p.w.press(&who, &p.goes_to(&lines[0], 2)).await?;
    ensure!(again.status == 409, "a second club got the same fee: {} {}", again.status, again.body);
    p.each_has_its_own_part(0).await?;

    // One of the first club, and one of the second.
    p.give_back(0).await?;
    p.give_back(4).await?;
    p.w.bank(Event::Payouts(OfPayouts::Beside { what: Beside::Fee, amount: -FEE, many: 1 })).await?;
    p.w.payout().await?;
    p.each_has_its_own_part(0).await?;
    p.w.power_cut().await?;
    p.w.start().await?;
    p.w.days(3).await?;
    p.each_has_its_own_part(0).await.map(drop)
}

/// One club has a member who pays in another currency than the others, besides a membership in the usual one.
#[tokio::test]
async fn one_run_with_two_currencies_adds_neither_to_the_other() -> Result<()> {
    let mut p = Places::open(2, &[], vec![Month::new(0, FIRST, "CAD", 7_700).with_no_card()]).await?;
    p.card_for(2).await?;
    let run = p.preview(FIRST).await?;
    let runs = [run];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.each_was_taken_once(&[FIRST]).await?;
    p.w.payout().await?;
    p.payouts_are_right().await?;
    p.no_sum_is_mixed(&runs[0], FIRST).await?;
    p.proven(&[FIRST]).await
}

/// Three people pay at a second club as well. One has a card of its own there, one has none, and for one the files name
/// the card of the first club again, which is as good there. The one without is billed, charged nothing on any night,
/// and a person sees them with what they owe.
#[tokio::test]
async fn whoever_has_no_card_at_a_club_is_billed_there_and_listed() -> Result<()> {
    let more =
        vec![Month::new(0, 1, "USD", 4_900), Month::new(1, 1, "USD", 4_900).with_no_card(), Month::new(2, 1, "USD", 5_900).with_the_card_of_the_first_club()];
    let p = Places::open(3, &[Club::new("Tidewater South", "USD")], more).await?;
    let runs = [p.preview(0).await?, p.preview(1).await?];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.proven(&[0, 1]).await
}

/// One person pays at two clubs with one stored card, which the files name at both. Each club takes its own month once,
/// whichever bills first, and also when both bill in the same moment.
#[tokio::test]
async fn one_card_pays_at_two_clubs_each_month_once() -> Result<()> {
    for order in [vec![vec![0], vec![1]], vec![vec![1], vec![0]], vec![vec![0, 1]], vec![vec![1, 0]]] {
        let more = vec![Month::new(0, 1, "USD", 4_900).with_the_card_of_the_first_club(), Month::new(1, 1, "USD", 4_900)];
        let p = Places::open(2, &[Club::new("Tidewater South", "USD")], more).await?;
        for together in &order {
            let mut runs = Vec::new();
            for club in together {
                runs.push(p.preview(*club).await?);
            }
            p.all_start(&runs).await?;
            p.finish(&runs).await?;
        }
        p.proven(&[0, 1]).await.with_context(|| format!("the clubs billed in this order: {order:?}"))?;
    }
    Ok(())
}

/// Somebody disputes what one of two clubs took from the card they have at both, or reports it as fraud. From then on
/// neither charges that card by itself, whichever club it was, and both show who did not pay. Somebody else goes on
/// paying at both.
async fn news_at_one_club_stops_the_card_at_both(fraud: bool) -> Result<()> {
    for at in [0, 1] {
        let more = vec![Month::new(0, 1, "USD", 4_900).with_the_card_of_the_first_club(), Month::new(1, 1, "USD", 4_900).with_the_card_of_the_first_club()];
        // The first two months are those of the first club, and then the two people come in the same order.
        let (theirs, of_another) = ([0, 2], [1, 3]);
        let mut p = Places::open(2, &[Club::new("Tidewater South", "USD")], more).await?;
        let march = [p.preview(0).await?, p.preview(1).await?];
        p.all_start(&march).await?;
        p.finish(&march).await?;
        p.each_was_taken_once(&[0, 1]).await?;

        if fraud {
            p.is_reported_as_fraud(theirs[at]).await?;
        } else {
            p.is_disputed(theirs[at]).await?;
        }
        p.w.days(30).await?;
        let april = [p.preview(0).await?, p.preview(1).await?];
        p.all_start(&april).await?;
        p.finish(&april).await?;
        p.w.days(8).await?;
        for club in [0, 1] {
            let place = || format!("the news was about club {at}, and this is about club {club}");
            p.has_paid(theirs[club], 1).await.with_context(place)?;
            p.is_left_over(theirs[club], &april[club]).await.with_context(place)?;
            p.has_paid(of_another[club], 2).await.with_context(place)?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_dispute_at_one_club_stops_the_card_at_both() -> Result<()> {
    news_at_one_club_stops_the_card_at_both(false).await
}

#[tokio::test]
async fn a_fraud_report_at_one_club_stops_the_card_at_both() -> Result<()> {
    news_at_one_club_stops_the_card_at_both(true).await
}

/// The provider does not have a card any more, and tells it to the address of one of two clubs that share an account
/// there. Neither asks for that card again, and both show who did not pay. Somebody else goes on paying at both.
#[tokio::test]
async fn a_card_that_is_gone_ends_at_both_clubs() -> Result<()> {
    let (mut p, theirs, of_another) = one_card_for_two_clubs().await?;
    for club in [0, 1] {
        p.bills(club).await?;
    }
    p.each_was_taken_once(&[0, 1]).await?;
    let before = p.card_is_gone(theirs[0]).await?;
    p.w.days(30).await?;
    let april = [p.bills(0).await?, p.bills(1).await?];
    p.w.days(8).await?;
    p.nobody_asks_for_what_is_gone(theirs[0], before).await?;
    for club in [0, 1] {
        p.has_paid(theirs[club], 1).await?;
        p.is_left_over(theirs[club], &april[club]).await?;
        p.has_paid(of_another[club], 2).await?;
    }
    Ok(())
}

/// The payer disputes what two clubs took from one card, and the two notices meet at the worst moment. The second waits
/// for the first. Neither holds what the other needs, and each payment shows its dispute.
#[tokio::test]
async fn two_disputes_about_one_card_never_wait_for_each_other() -> Result<()> {
    let (p, theirs, _) = one_card_for_two_clubs().await?;
    for club in [0, 1] {
        p.bills(club).await?;
    }
    p.are_disputed_across(theirs).await?;
    p.each_shows_its_dispute(&p.payments_of(theirs).await?).await
}

/// Somebody pays at two clubs with one card and disputes all six months so far, while both clubs are charging the card
/// for the next one. The six notices and the answers to the charges arrive in the same moment. None is lost: each payment
/// shows its dispute, what was taken counts as paid, and from then on neither club charges that card by itself.
#[tokio::test]
async fn many_disputes_and_answers_about_one_card_at_once_are_all_kept() -> Result<()> {
    let (mut p, theirs, of_another) = one_card_for_two_clubs().await?;
    for _ in 0..3 {
        p.bills(0).await?;
        p.bills(1).await?;
        p.w.days(31).await?;
    }
    let june = [p.preview(0).await?, p.preview(1).await?];
    p.w.bank(Event::AnswersWait { on: true }).await?;
    p.all_start(&june).await?;
    p.is_being_asked(&theirs, 8).await?;
    let disputed = p.all_is_disputed_while_answers_come(&theirs).await?;
    ensure!(disputed.len() == 6, "six payments were to be disputed, and there were {disputed:?}");
    p.finish(&june).await?;
    p.each_shows_its_dispute(&disputed).await?;
    for month in theirs.iter().chain(&of_another) {
        p.has_paid(*month, 4).await?;
        ensure!(p.payment_states(*month).await? == vec!["paid"; 4], "AN ANSWER IS LOST: {:?}", p.payment_states(*month).await?);
    }

    p.w.days(31).await?;
    let july = [p.preview(0).await?, p.preview(1).await?];
    p.all_start(&july).await?;
    p.finish(&july).await?;
    p.w.days(8).await?;
    for club in [0, 1] {
        p.has_paid(theirs[club], 4).await?;
        p.is_left_over(theirs[club], &july[club]).await?;
        p.has_paid(of_another[club], 5).await?;
    }
    p.each_shows_its_dispute(&disputed).await
}

/// Two people belong to one group of clubs, and never to the same of the other two. The files name the card of the first
/// for the second. That line is refused although no club has the card twice, and nobody pays for somebody else.
#[tokio::test]
async fn a_card_pays_for_nobody_else_at_another_club() -> Result<()> {
    let more = vec![Month::new(0, 1, "USD", 4_900).with_the_card_of_the_first_club(), Month::new(1, 2, "USD", 5_900).with_the_card_of(0)];
    let p = Places::open(2, &[Club::new("Tidewater South", "USD"), Club::new("Tidewater West", "USD")], more).await?;
    for club in [0, 1, 2] {
        p.bills(club).await?;
    }
    p.proven(&[0, 1, 2]).await
}

/// The files name the card of one person for another at the same club. That line is refused and named, the other one is billed and
/// listed, and their month is never taken from the person whose card it is.
#[tokio::test]
async fn a_card_pays_for_nobody_but_its_payer() -> Result<()> {
    let more = vec![Month::new(0, 1, "USD", 4_900).with_the_card_of_the_first_club(), Month::new(1, 1, "USD", 5_900).with_the_card_of(0)];
    let p = Places::open(2, &[Club::new("Tidewater South", "USD")], more).await?;
    let runs = [p.preview(0).await?, p.preview(1).await?];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.proven(&[0, 1]).await
}

/// The second club collects through another account at the provider, where the card of the first is not known. The files
/// name it there all the same. That line is refused with the reason, the month is billed, taken from nobody, and listed.
/// Somebody else has a card that is stored for that club, and pays with it.
#[tokio::test]
async fn a_card_is_no_good_where_another_account_collects() -> Result<()> {
    let more = vec![Month::new(0, 1, "USD", 4_900).with_a_card_that_is_unknown_there(), Month::new(1, 1, "USD", 5_900)];
    let p = Places::open(2, &[Club::new("Tidewater South", "USD").with_another_account()], more).await?;
    let runs = [p.preview(0).await?, p.preview(1).await?];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.proven(&[0, 1]).await
}

/// The files name one card at two clubs before it is known where these collect, and it turns out to be in different
/// accounts. Nothing shows at which of them the card is stored, so neither charges it, and both list the month. Somebody
/// else has a card for each club, and pays with it.
#[tokio::test]
async fn a_card_shown_nowhere_is_held_at_clubs_that_collect_in_different_accounts() -> Result<()> {
    let more = vec![
        Month::new(0, 1, "USD", 4_900).with_a_card_shown_nowhere(),
        Month::new(0, 2, "USD", 5_900).with_a_card_shown_nowhere(),
        Month::new(1, 1, "USD", 4_900),
        Month::new(1, 2, "USD", 5_900),
    ];
    let p = Places::open(2, &[Club::new("Tidewater South", "USD"), Club::new("Quayside", "USD").with_another_account()], more).await?;
    let runs = [p.preview(0).await?, p.preview(1).await?, p.preview(2).await?];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.proven(&[0, 1, 2]).await
}

/// Two people with one card each, which pays at both clubs. The months of the first person come first, then those of the second.
async fn one_card_for_two_clubs() -> Result<(Places, [usize; 2], [usize; 2])> {
    let more = vec![Month::new(0, 1, "USD", 4_900).with_the_card_of_the_first_club(), Month::new(1, 1, "USD", 4_900).with_the_card_of_the_first_club()];
    Ok((Places::open(2, &[Club::new("Tidewater South", "USD")], more).await?, [0, 2], [1, 3]))
}

/// The bank refuses a card at one club in the morning. The other club bills on the same day and leaves that card alone
/// until the next one, whichever club was first. Then each month is taken once.
#[tokio::test]
async fn a_card_refused_at_one_club_is_left_alone_at_the_other_that_day() -> Result<()> {
    for first in [0, 1] {
        let (mut p, theirs, of_another) = one_card_for_two_clubs().await?;
        let other = 1 - first;
        p.is_refused(theirs[first], 1).await?;
        p.bills(first).await?;
        ensure!(p.asked_and_refused(&theirs).await? == (1, 1), "the card was not refused once, so this story shows nothing");
        // Longer than two charges sent at once can be apart.
        tokio::time::sleep(std::time::Duration::from_secs(25)).await;
        p.bills(other).await?;
        ensure!(p.asked_and_refused(&theirs).await? == (1, 1), "REFUSED TODAY at club {first}, and club {other} asked for the same card again");
        for month in of_another {
            p.has_paid(month, 1).await?;
        }
        p.w.days(1).await?;
        p.has_paid(theirs[other], 1).await.context("the day after, at the club that had waited")?;
        p.w.days(8).await?;
        ensure!(p.asked_and_refused(&theirs).await? == (3, 1), "each club takes its month once after one refusal: {:?}", p.asked_and_refused(&theirs).await?);
        p.a_refusal_ends_the_day(&theirs).await?;
        p.has_paid(theirs[other], 1).await?;
    }
    Ok(())
}

/// Both clubs bill in the same moment and the bank refuses the card at both, which nobody could know. After that it is
/// left alone for the day, and no club asks for it twice on any day.
#[tokio::test]
async fn a_card_refused_at_two_clubs_at_once_is_tried_once_a_day_at_each() -> Result<()> {
    let (mut p, theirs, of_another) = one_card_for_two_clubs().await?;
    p.is_refused(theirs[0], 2).await?;
    let runs = [p.preview(0).await?, p.preview(1).await?];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.a_refusal_ends_the_day(&theirs).await?;
    for month in of_another {
        p.has_paid(month, 1).await?;
    }
    p.w.days(12).await?;
    p.a_refusal_ends_the_day(&theirs).await?;
    ensure!(p.asked_and_refused(&theirs).await? == (4, 2), "each club takes its month once after two refusals: {:?}", p.asked_and_refused(&theirs).await?);
    Ok(())
}

/// The card was refused at one club today. Somebody who signed in charges it at the other club on the same day, which
/// is theirs to decide, and that month is not taken again by itself.
#[tokio::test]
async fn a_person_may_charge_a_card_that_another_club_was_refused_today() -> Result<()> {
    let (mut p, theirs, _) = one_card_for_two_clubs().await?;
    p.is_refused(theirs[0], 1).await?;
    p.bills(0).await?;
    tokio::time::sleep(std::time::Duration::from_secs(25)).await;
    p.bills(1).await?;
    ensure!(p.asked_and_refused(&theirs).await? == (1, 1), "REFUSED TODAY at one club, and the other asked for the same card by itself");
    ensure!(p.staff_charge(theirs[1]).await?, "a person asked for this charge, and Harbor did not let them");
    p.has_paid(theirs[1], 1).await?;
    p.w.days(8).await?;
    p.has_paid(theirs[1], 1).await?;
    ensure!(p.asked_and_refused(&theirs).await? == (3, 1), "each club takes its month once: {:?}", p.asked_and_refused(&theirs).await?);
    Ok(())
}

/// The bank refuses the card every time, at both clubs. After six refusals within 30 days, counted over both, nobody
/// asks for it any more at either, and both clubs show who did not pay.
#[tokio::test]
async fn six_refusals_of_a_card_count_over_all_clubs() -> Result<()> {
    let (mut p, theirs, of_another) = one_card_for_two_clubs().await?;
    p.is_refused(theirs[0], 40).await?;
    let runs = [p.bills(0).await?, p.bills(1).await?];
    for day in 0..14 {
        p.w.days(1).await?;
        if p.asked_and_refused(&theirs).await?.1 >= 6 {
            break;
        }
        // Harbor asks less often by itself than a day apart, so somebody at the desk does, by turns.
        p.staff_charge(theirs[day % 2]).await?;
    }
    let (asked, refused) = p.asked_and_refused(&theirs).await?;
    ensure!((asked, refused) == (6, 6), "SIX IN 30 DAYS: the card was asked for {asked} times and refused {refused} times");
    for month in theirs {
        ensure!(p.asked_and_refused(&[month]).await?.1 > 0, "the refusals were all at one club, so this story shows nothing");
    }
    for _ in 0..5 {
        p.w.days(1).await?;
        for month in theirs {
            ensure!(!p.staff_charge(month).await?, "a card that was refused six times could be charged once more");
        }
    }
    ensure!(p.asked_and_refused(&theirs).await? == (6, 6), "SIX IN 30 DAYS: the card was asked for again");
    for club in [0, 1] {
        p.is_left_over(theirs[club], &runs[club]).await?;
        p.has_paid(of_another[club], 1).await?;
    }
    Ok(())
}

/// The system from before takes March from somebody who pays at two clubs, and its notice names only the payer. Nobody
/// can tell which club it was for, so neither charges them, and one entry on the list says so. Then a person says which.
/// That club never takes this month, and the other one does, once.
async fn an_old_charge_may_mean_two_clubs(one_card: bool) -> Result<()> {
    for (meant, free) in [(0, 1), (1, 0)] {
        let months = [Month::new(0, 1, "USD", 12_900), Month::new(1, 1, "USD", 4_900)];
        let more = months.into_iter().map(|m| if one_card { m.with_the_card_of_the_first_club() } else { m }).collect();
        let mut p = Places::open(2, &[Club::new("Tidewater South", "USD")], more).await?;
        let (theirs, of_another) = ([0, 2], [1, 3]);
        p.another_system_was_here().await?;
        p.is_taken_by_the_other_system(theirs[0]).await?;

        p.bills(free).await?;
        p.bills(meant).await?;
        p.w.days(3).await?;
        for club in [0, 1] {
            ensure!(p.asked_and_refused(&theirs[club..=club]).await?.0 == 0, "PAID TWICE: the other system took one of these months, and club {club} charged");
            p.has_paid(of_another[club], 1).await?;
        }
        let waits = p.one_waits_for_a_word().await?;

        p.it_was_for(&waits, theirs[meant]).await?;
        p.nothing_waits_for_a_word().await?;
        p.bills(free).await?;
        p.bills(meant).await?;
        p.w.days(3).await?;
        p.has_paid(theirs[free], 1).await.context("the club that the payment was not for")?;
        p.has_paid(theirs[meant], 0).await.context("the club that the payment was for")?;
        for month in of_another {
            p.has_paid(month, 1).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_old_charge_that_may_mean_two_clubs_holds_both_until_a_person_says() -> Result<()> {
    an_old_charge_may_mean_two_clubs(false).await
}

#[tokio::test]
async fn an_old_charge_to_the_card_of_two_clubs_holds_both_until_a_person_says() -> Result<()> {
    an_old_charge_may_mean_two_clubs(true).await
}

/// Three clubs share a key at Stripe, which sends all their notices to the address of the first, and a fourth has a key
/// and an address of its own. Somebody disputes at the second club and somebody's card is gone there. At the third a
/// payment is reported as fraud and a debit comes back. Each of them is charged no more by itself at that club, with a
/// name on its list. What they pay at the other clubs goes on, and so does everything of the fourth.
#[tokio::test]
async fn what_is_told_to_one_club_counts_for_all_of_its_key_at_stripe() -> Result<()> {
    const DISPUTES: usize = 0;
    const GONE: usize = 1;
    const FRAUD: usize = 2;
    const DEBIT: usize = 3;
    const PEOPLE: usize = 5;
    const CLUBS: usize = 4;
    let month = |club: usize, person: usize| club * PEOPLE + person;
    let mut more = Vec::new();
    for (club, amount) in [(1, 4_900), (2, 5_900), (3, 6_900)] {
        for person in 0..PEOPLE {
            let m = Month::new(person, club, "USD", amount);
            more.push(if (club, person) == (2, DEBIT) { m.by_debit() } else { m });
        }
    }
    let clubs = [Club::new("Tidewater South", "USD"), Club::new("Tidewater East", "USD"), Club::new("Quayside", "USD").with_its_own_key()];
    let mut p = Places::open_with_stripe(PEOPLE, &clubs, more).await?;
    for club in 0..CLUBS {
        p.bills(club).await?;
    }
    p.w.debits_arrive().await?;
    p.each_was_taken_once(&[0, 1, 2, 3]).await?;

    p.is_disputed(month(1, DISPUTES)).await?;
    p.card_is_gone(month(1, GONE)).await?;
    p.is_reported_as_fraud(month(2, FRAUD)).await?;
    p.debit_comes_back(month(2, DEBIT)).await?;
    p.w.days(30).await?;
    let mut april = Vec::new();
    for club in 0..CLUBS {
        april.push(p.bills(club).await?);
    }
    p.w.days(8).await?;
    let stopped = [(1, DISPUTES), (1, GONE), (2, FRAUD), (2, DEBIT)];
    for (club, run) in april.iter().enumerate() {
        for person in 0..PEOPLE {
            let place = || format!("person {person} at club {club}");
            if stopped.contains(&(club, person)) {
                p.has_paid(month(club, person), 1).await.with_context(place)?;
                p.is_left_over(month(club, person), run).await.with_context(place)?;
            } else {
                p.has_paid(month(club, person), 2).await.with_context(place)?;
            }
        }
    }
    Ok(())
}

/// What the first member pays of the membership of the second.
const PART: i64 = 5_000;

/// The first member pays 50.00 a month of what the second has. In April the second belongs to another club, which collects through
/// an account of its own at the provider. Its bills and its money are its own, also those of the other payer.
async fn a_shared_member_moved(the_other_has_a_card_there: bool) -> Result<(Places, i64)> {
    let swims = |person, amount| Month::new(person, 1, "USD", amount);
    let mut more = vec![swims(1, 5_900)];
    if the_other_has_a_card_there {
        more.push(swims(0, THEIRS));
    }
    let swimming: i64 = more.iter().map(|m| m.amount).sum();
    let mut p = Places::open(3, &[Club::new("Tidewater South", "USD").with_another_account()], more).await?;
    p.w.split(1, 0, PART).await?;
    p.bills(0).await?;
    p.is_paid_to_the_second(swimming).await?;
    p.sells_the_plan(1, "USD").await?;
    p.moves_to(1, 1, "2031-04-01").await?;
    while p.w.today()?.month() < 4 {
        p.w.days(1).await?;
    }
    p.bills(0).await?;
    Ok((p, swimming))
}

async fn a_shared_member_moves(the_other_has_a_card_there: bool) -> Result<()> {
    let (p, swimming) = a_shared_member_moved(the_other_has_a_card_there).await?;
    let from_the_other = if the_other_has_a_card_there { PART } else { 0 };
    p.is_paid_to_the_second(swimming + PRICE - PART + from_the_other).await?;
    p.w.bills_stay_at_their_club().await?;
    let there = p.number_of(1);
    let (one, other) = (p.w.is_billed_at(there, 1).await?, p.w.is_billed_at(there, 0).await?);
    let wanted = (2 * 5_900 + PRICE - PART, if the_other_has_a_card_there { 2 * THEIRS } else { 0 } + PART);
    ensure!((one, other) == wanted, "the second club has billed the two of them {wanted:?} by now, and Harbor says {:?}", (one, other));
    Ok(())
}

#[tokio::test]
async fn whoever_pays_a_part_pays_it_to_the_club_the_member_moved_to() -> Result<()> {
    a_shared_member_moves(true).await
}

/// What the first member pays at the second club for their own, and which month of the story that is.
const THEIRS: i64 = 4_900;
const AT_THE_SECOND: usize = 4;

/// The card at the second club is refused in the run, so the bill is open afterwards.
async fn the_run_was_refused() -> Result<(Places, (String, String, i64))> {
    let (p, _) = a_shared_member_moved(true).await?;
    p.is_refused(AT_THE_SECOND, 1).await?;
    p.bills(1).await?;
    let bill = p.bill_of_the_second(0, PART, THEIRS).await?;
    ensure!(p.taken_for_the_second(&bill.0).await? == 0, "the bank refused the card in the run, and something was taken");
    Ok((p, bill))
}

/// The bill is paid once to the second club. The first one has asked the card of this payer for its own two months, and never again.
async fn the_second_club_has_it(p: &Places, bill: &(String, String, i64), by: &str) -> Result<()> {
    let taken = p.taken_for_the_second(&bill.0).await?;
    let listed = p.is_listed_as_owing(0).await?;
    ensure!(taken == bill.2, "{} is owed to the second club, {taken} was taken for it {by}, and the clubs list {listed:?} as owed", bill.2);
    ensure!(listed == [0, 0], "all is paid, and the clubs list {listed:?} as owed");
    let asked = p.asked_at_the_first(0).await?;
    ensure!(asked == 2, "THE OLD CARD WAS ASKED: the first club has billed two months, and its account was asked {asked} times");
    eprintln!("{taken} was taken once {by}, through the account of the second club, and the first was not asked for it");
    Ok(())
}

/// Harbor tries again by itself in the days after the run, and the money is for the second club.
#[tokio::test]
async fn harbor_collects_the_part_of_the_other_only_for_the_club_that_billed_it() -> Result<()> {
    let (mut p, bill) = the_run_was_refused().await?;
    p.w.days(12).await?;
    the_second_club_has_it(&p, &bill, "by Harbor itself").await
}

/// Staff press the button to charge the stored card for that bill a day after the run, and Harbor asks nobody again.
#[tokio::test]
async fn staff_charge_the_part_of_the_other_only_for_the_club_that_billed_it() -> Result<()> {
    let (mut p, bill) = the_run_was_refused().await?;
    p.w.days(1).await?;
    let said = p.staff_charge_a_bill(&bill).await?;
    the_second_club_has_it(&p, &bill, "by staff").await.with_context(|| format!("staff were told {}: {}", said.status, said.body))?;
    p.w.days(12).await?;
    the_second_club_has_it(&p, &bill, "by staff, and in the twelve days after").await
}

/// Without a card at the second club nothing is taken. That club lists what is owed to it, and the first one does not.
#[tokio::test]
async fn the_second_club_lists_the_part_that_nobody_paid() -> Result<()> {
    let (mut p, _) = a_shared_member_moved(false).await?;
    p.bills(1).await?;
    let bill = p.bill_of_the_second(0, PART, 0).await?;
    p.w.days(12).await?;
    let taken = p.taken_for_the_second(&bill.0).await?;
    ensure!(taken == 0, "they have no card at the second club, and {taken} was taken");
    let listed = p.is_listed_as_owing(0).await?;
    ensure!(listed == [0, PART], "{PART} is owed to the second club, and the clubs list {listed:?} as owed");
    Ok(())
}

/// The second club, which collects through an account of its own at the provider. The first two pay there for something of their own.
fn south() -> Club {
    Club::new("Tidewater South", "USD").with_another_account()
}

async fn both_swim_there() -> Result<Places> {
    Places::open(3, &[south()], vec![Month::new(1, 1, "USD", 5_900), Month::new(0, 1, "USD", THEIRS)]).await
}

/// Over this many months, the membership of the second member was billed in full, and the first paid the fixed amount once for each.
async fn is_billed_once_a_month(p: &Places, months: i64) -> Result<()> {
    let billed = p.billed_for(1).await?;
    let of = |who: &str| -> i64 { billed.iter().filter(|((_, payer), _)| payer == who).map(|(_, minor)| minor).sum() };
    ensure!(
        (of("Ada0"), of("Ada1")) == (months * PART, months * (PRICE - PART)),
        "in {months} months the first pays {PART} each time and the second the rest of {PRICE}, and by club and payer they were billed {billed:?}"
    );
    eprintln!("{months} months of this membership were billed: {billed:?}");
    Ok(())
}

/// The second member moves on the fifteenth of April. Both clubs bill a part of that month, and the fixed amount is paid once for it.
#[tokio::test]
async fn a_move_within_a_month_takes_the_part_of_the_other_once() -> Result<()> {
    let mut p = both_swim_there().await?;
    p.w.split(1, 0, PART).await?;
    p.bills(0).await?;
    p.bills(1).await?;
    p.sells_the_plan(1, "USD").await?;
    p.moves_to(1, 1, "2031-04-15").await?;
    for first in ["2031-04-01", "2031-05-01"] {
        p.w.until(first, true).await?;
        p.bills(0).await?;
        p.bills(1).await?;
    }
    p.w.days(12).await?;
    is_billed_once_a_month(&p, 3).await?;
    p.each_club_has_its_own_money().await?;
    for person in 0..2 {
        let listed = p.is_listed_as_owing(person).await?;
        ensure!(listed == [0, 0], "every card was good, and the clubs list {listed:?} of Ada{person} as owed");
    }
    Ok(())
}

/// The card of the first member was refused at the old club just before the second moved. That bill, with the fixed amount on it, stays
/// at the old club and is paid there once, while the new club bills its own months.
#[tokio::test]
async fn an_open_bill_of_the_old_club_is_paid_there_after_the_move() -> Result<()> {
    const OPEN: i64 = PRICE + PART;
    let mut p = both_swim_there().await?;
    p.w.split(1, 0, PART).await?;
    p.bills(0).await?;
    p.bills(1).await?;
    p.sells_the_plan(1, "USD").await?;
    p.moves_to(1, 1, "2031-05-01").await?;
    p.w.until("2031-04-29", true).await?;
    p.is_refused(FIRST, 1).await?;
    p.bills(0).await?;
    p.bills(1).await?;
    ensure!(p.is_open_at(0, "Ada0").await? == OPEN, "the bank refused the card, and {} is open", p.is_open_at(0, "Ada0").await?);
    p.w.until("2031-05-01", true).await?;
    p.bills(1).await?;
    let open = [p.is_open_at(0, "Ada0").await?, p.is_open_at(1, "Ada0").await?];
    ensure!(open == [OPEN, 0], "the old bill stays where it is and the new club's is paid, and open at the two are {open:?}");
    p.bills(0).await?;
    p.w.days(12).await?;
    is_billed_once_a_month(&p, 3).await?;
    p.each_club_has_its_own_money().await?;
    let open = [p.is_open_at(0, "Ada0").await?, p.is_open_at(1, "Ada0").await?];
    ensure!(open == [0, 0], "the old bill was to be paid at the old club, and open at the two are {open:?}");
    let listed = p.is_listed_as_owing(0).await?;
    ensure!(listed == [0, 0], "all is paid, and the clubs list {listed:?} as owed");
    Ok(())
}

/// Another system still charges both clubs when its files move the second member. At the switch the new club bills both of them, once,
/// and the old one bills nothing of that membership.
#[tokio::test]
async fn a_member_whom_a_file_moved_is_billed_by_the_new_club_with_the_part_of_the_other() -> Result<()> {
    let mut p = both_swim_there().await?;
    p.files_of_the_other_system(&south(), PART, false).await?;
    p.files_of_the_other_system(&south(), PART, true).await?;
    p.harbor_charges_both().await?;
    for (months, first) in [(1, "2031-03-03"), (2, "2031-04-01")] {
        p.w.until(first, true).await?;
        p.bills(0).await?;
        p.bills(1).await?;
        is_billed_once_a_month(&p, months).await?;
        let billed = p.billed_for(1).await?;
        ensure!(billed.keys().all(|(club, _)| *club == 1), "the old club has billed a membership that it no longer has: {billed:?}");
    }
    p.w.days(12).await?;
    is_billed_once_a_month(&p, 2).await?;
    p.each_club_has_its_own_money().await?;
    let listed = p.is_listed_as_owing(0).await?;
    ensure!(listed == [0, 0], "every card was good, and the clubs list {listed:?} as owed");
    Ok(())
}

/// Harbor charges both clubs when a file moves the second member and makes the part of the first another one. Until somebody says
/// yes, March is billed by the old club with the old part. After a yes it is billed by the new club with the new one.
async fn a_file_moves_a_member_and_changes_the_part(yes: bool) -> Result<()> {
    const ANOTHER: i64 = 7_000;
    let mut p = both_swim_there().await?;
    p.files_of_the_other_system(&south(), PART, false).await?;
    p.harbor_charges_both().await?;
    p.w.harbor_charges_everybody().await?;
    let next = p.files_with_a_part(&south(), ANOTHER, true)?;
    let asked = if yes { p.w.agrees_to(next).await? } else { p.w.loads_without_a_yes(next, false).await? };
    p.bills(0).await?;
    p.bills(1).await?;
    let (club, part) = if yes { (1, ANOTHER) } else { (0, PART) };
    let billed = p.billed_for(1).await?;
    let wanted = [((club, "Ada0".to_string()), part), ((club, "Ada1".to_string()), PRICE - part)];
    ensure!(billed == wanted.into(), "{}, and by club and payer March was billed {billed:?}", if yes { "SOMEBODY SAID YES" } else { "NOBODY SAID YES" });
    p.w.days(12).await?;
    p.each_club_has_its_own_money().await?;
    let question = asked.iter().find(|a| a["number"] == "M1").with_context(|| format!("NOBODY IS ASKED about the second member: {asked:?}"))?;
    for what in ["club", "shared"] {
        ensure!(list(&question["differs"]).iter().any(|c| c["what"] == what), "THE QUESTION DOES NOT SAY that {what} changes: {question}");
    }
    Ok(())
}

#[tokio::test]
async fn a_file_that_moves_a_member_and_changes_a_part_waits_for_a_yes() -> Result<()> {
    a_file_moves_a_member_and_changes_the_part(false).await
}

#[tokio::test]
async fn a_member_and_a_part_go_to_the_new_club_together_after_a_yes() -> Result<()> {
    a_file_moves_a_member_and_changes_the_part(true).await
}

/// The old club has billed March when a file moves the second member. Nobody can say yes to that any more, so the old club bills April too.
#[tokio::test]
async fn a_file_moves_nobody_whom_harbor_has_billed() -> Result<()> {
    let mut p = both_swim_there().await?;
    p.files_of_the_other_system(&south(), PART, false).await?;
    p.harbor_charges_both().await?;
    p.w.harbor_charges_everybody().await?;
    p.bills(0).await?;
    p.bills(1).await?;
    let (path, asked) = p.w.files_win(p.files_with_a_part(&south(), PART, true)?).await?;
    let question = asked.iter().find(|a| a["number"] == "M1").with_context(|| format!("NOBODY IS ASKED about the second member: {asked:?}"))?;
    let said = p.w.says_yes_to(&path, &asked).await?;
    ensure!(said.status == 409, "A FILE MOVED a member whom Harbor has billed: {} {}", said.status, said.body);
    ensure!(!question["cannot"].is_null(), "THE QUESTION DOES NOT SAY that this cannot be: {question}");
    let clubs = list(&question["differs"]).iter().find(|c| c["what"] == "club").map(ToString::to_string).unwrap_or_default();
    ensure!(clubs.contains("Tidewater North") && clubs.contains("Tidewater South"), "THE QUESTION DOES NOT NAME both clubs: {question}");
    p.w.until("2031-04-01", true).await?;
    p.bills(0).await?;
    p.bills(1).await?;
    p.w.days(12).await?;
    is_billed_once_a_month(&p, 2).await?;
    let billed = p.billed_for(1).await?;
    ensure!(billed.keys().all(|(club, _)| *club == 0), "the new club has billed somebody who did not move: {billed:?}");
    p.each_club_has_its_own_money().await
}

/// A company pays the fixed amount, by a card that the old club has. The new club bills the company itself and asks nobody's card for it.
#[tokio::test]
async fn a_company_that_pays_a_part_is_billed_by_the_club_the_member_moved_to() -> Result<()> {
    let mut p = Places::open(3, &[south()], vec![Month::new(1, 1, "USD", 5_900)]).await?;
    let company = p.w.company_pays(1, PART, "visa").await?;
    let name = format!("Company{company}");
    p.bills(0).await?;
    p.bills(1).await?;
    p.sells_the_plan(1, "USD").await?;
    p.moves_to(1, 1, "2031-04-01").await?;
    p.w.until("2031-04-01", true).await?;
    p.bills(0).await?;
    p.bills(1).await?;
    p.w.days(12).await?;
    let billed = p.billed_for(1).await?;
    let wanted = [((0, "Ada1".into()), PRICE - PART), ((0, name.clone()), PART), ((1, "Ada1".into()), PRICE - PART), ((1, name.clone()), PART)];
    ensure!(billed == wanted.into(), "each club bills its month of this membership, the company's part too, and they billed {billed:?}");
    p.each_club_has_its_own_money().await?;
    let asked = p.asked_at_the_first(company).await?;
    ensure!(asked == 1, "THE OLD CARD WAS ASKED: the old club has billed the company one month, and its card was asked {asked} times");
    let open = [p.is_open_at(0, &name).await?, p.is_open_at(1, &name).await?];
    ensure!(open == [0, PART], "the company has not paid the new club yet, and open at the two are {open:?}");
    Ok(())
}

/// They have never paid at that club. Until they give it a card they owe it there, and the club from before takes nothing for it.
#[tokio::test]
async fn whoever_has_no_card_at_the_new_club_pays_nothing_to_the_old_one() -> Result<()> {
    a_shared_member_moves(false).await
}
