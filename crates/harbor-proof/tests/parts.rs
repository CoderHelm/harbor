//! Payouts at Stripe, which tells them page after page and keeps none of it ready. Whatever happens between two pages, a payout
//! is in the books whole and once, or not at all.

use anyhow::{Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::payouts::{Beside, List, OfPayouts};
use harbor_proof::places::{Club, Month, Places};

const PEOPLE: usize = 4;

/// March is paid at every club. One payment was given back, one is disputed, and beside them the account has fees, what another
/// system took, and something that nobody can name. The payout is for less than all of that comes to.
async fn a_long_payout(others: &[Club]) -> Result<Places> {
    let more =
        if others.is_empty() { Vec::new() } else { vec![Month::new(0, 1, "USD", 4_900), Month::new(1, 1, "USD", 4_900), Month::new(2, 2, "USD", 5_900)] };
    let p = Places::open_with_stripe(PEOPLE, others, more).await?;
    for club in 0..=others.len() {
        p.bills(club).await?;
    }
    p.give_back(0).await?;
    p.is_disputed(1).await?;
    for (what, amount, many) in [(Beside::Fee, -15, 230), (Beside::Elsewhere, 8_800, 3), (Beside::Other, 40, 2)] {
        p.w.of_payouts(OfPayouts::Beside { what, amount, many }).await?;
    }
    p.w.of_payouts(OfPayouts::Differs(-700)).await?;
    Ok(p)
}

fn two_more() -> [Club; 2] {
    [Club::new("Tidewater South", "USD"), Club::new("Tidewater East", "USD")]
}

/// A second payout, with a payment that is given back after the first one, and quiet nights. Nothing comes a second time.
async fn and_goes_on(mut p: Places) -> Result<()> {
    p.payouts_are_whole(true).await?;
    p.give_back(2).await?;
    p.w.payout().await?;
    p.until_payouts_are_whole().await?;
    p.w.days(3).await?;
    p.payouts_are_whole(true).await?;
    ensure!(p.payouts_in_the_books().await? == 2, "the provider paid out twice");
    Ok(())
}

/// The power goes while Harbor waits for the first page, then for the second, and then for the last.
async fn the_power_goes_at_every_page(others: &[Club]) -> Result<()> {
    let mut p = a_long_payout(others).await?;
    p.w.bank(Event::Payout).await?;
    for page in 0..3 {
        let before = p.w.pages_asked().await?.len();
        p.w.of_payouts(OfPayouts::Stands { list: List::Lines, page }).await?;
        let word = p.w.word_goes_out();
        // Harbor has the notice since the first time. After the power went, the hourly work reads the payout again.
        let hourly = if page > 0 { Some(p.w.the_hourly_work_begins().await?) } else { None };
        p.somebody_waits_for(List::Lines, page, before).await?;
        ensure!(p.payouts_in_the_books().await? == 0, "page {page} is not there yet, and the payout is in the books");
        p.w.power_cut().await?;
        if let Some(mut hourly) = hourly {
            hourly.kill().await?;
        }
        p.w.of_payouts(OfPayouts::GoesOn).await?;
        word.await??;
        p.w.start().await?;
        p.payouts_are_whole(false).await?;
    }
    p.w.deliver().await?;
    p.w.an_hour_goes_by().await?;
    p.until_payouts_are_whole().await?;
    and_goes_on(p).await
}

#[tokio::test]
async fn a_payout_is_whole_when_the_power_went_at_every_page() -> Result<()> {
    the_power_goes_at_every_page(&[]).await
}

#[tokio::test]
async fn a_payout_of_three_clubs_is_whole_when_the_power_went_at_every_page() -> Result<()> {
    the_power_goes_at_every_page(&two_more()).await
}

/// The provider keeps one page back for so long that Harbor begins anew and reads all of it. Then the old page comes.
async fn a_page_comes_when_all_was_read_anew(page: usize) -> Result<()> {
    let p = a_long_payout(&two_more()).await?;
    p.w.bank(Event::Payout).await?;
    let before = p.w.pages_asked().await?.len();
    p.w.of_payouts(OfPayouts::Stands { list: List::Lines, page }).await?;
    let word = p.w.word_goes_out();
    p.somebody_waits_for(List::Lines, page, before).await?;
    p.w.an_hour_goes_by().await?;
    p.until_payouts_are_whole().await?;
    p.w.of_payouts(OfPayouts::GoesOn).await?;
    word.await??;
    p.w.deliver().await?;
    and_goes_on(p).await
}

#[tokio::test]
async fn the_first_page_comes_when_all_was_read_anew() -> Result<()> {
    a_page_comes_when_all_was_read_anew(0).await
}

#[tokio::test]
async fn the_last_page_comes_when_all_was_read_anew() -> Result<()> {
    a_page_comes_when_all_was_read_anew(2).await
}
