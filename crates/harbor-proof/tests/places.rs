//! Several clubs at one Harbor, and more than one currency.

use anyhow::{Result, ensure};
use harbor_proof::places::{Club, FIRST, Month, Places};

/// Three clubs bill in the same moment. Two people pay at two or three of them, with a card for each.
#[tokio::test]
async fn clubs_that_bill_at_once_take_each_month_once() -> Result<()> {
    let more = vec![Month::new(0, 1, "USD", 4_900), Month::new(0, 2, "USD", 5_900), Month::new(1, 1, "USD", 4_900), Month::new(2, 2, "USD", 5_900)];
    let p = Places::open(4, &[Club::new("Tidewater South", "USD"), Club::new("Tidewater East", "USD")], more).await?;
    let runs = [p.preview(0).await?, p.preview(1).await?, p.preview(2).await?];
    p.all_start(&runs).await?;
    p.finish(&runs).await?;
    p.proven(&[0, 1, 2]).await
}

/// The key of one club is wrong. The two others bill as if it were not there, and nobody of the third counts as
/// refused. Once its key is right, its own months are taken, each once.
#[tokio::test]
async fn a_club_that_cannot_charge_stops_no_other() -> Result<()> {
    let more = vec![Month::new(0, 1, "USD", 4_900), Month::new(1, 1, "USD", 4_900), Month::new(0, 2, "USD", 5_900), Month::new(2, 2, "USD", 5_900)];
    let mut p = Places::open(3, &[Club::new("Tidewater South", "USD"), Club::new("Tidewater East", "USD").with_a_wrong_key()], more).await?;
    let runs = [p.preview(2).await?, p.preview(0).await?, p.preview(1).await?];
    p.all_start(&runs).await?;
    p.finish(&runs[1..]).await?;
    p.each_was_taken_once(&[0, 1]).await?;
    let stopped = &p.runs(&runs[..1]).await?[0];
    ensure!(stopped["state"] != "done", "the run of a club without a key says it is done: {stopped}");
    ensure!(stopped["failure"].is_string() || stopped["left_over"].as_i64() > Some(0), "nobody is told why the run stands still: {stopped}");

    p.key_is_right().await?;
    if stopped["state"] == "paused" {
        p.w.act(&runs[0], serde_json::json!({ "action": "resume" })).await?;
    }
    p.w.days(1).await?;
    p.finish(&runs[..1]).await?;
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

/// Three people pay at a second club as well. One has a card there, one has none, and for one the files name the card
/// of the first club again, which Harbor keeps for one club only. The two are billed, charged nothing on any night, and
/// a person sees both with what they owe. Nobody takes their month from the card of the other club.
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
