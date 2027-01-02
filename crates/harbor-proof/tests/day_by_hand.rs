//! Somebody at the desk says until when the old system billed a member whose files never said it.

use anyhow::{Result, ensure};
use harbor_proof::settled::EXTRA;
use harbor_proof::world::{Member, PRICE, World};
use serde_json::json;

async fn named(w: &World) -> Result<bool> {
    Ok(w.nobody_knows_about().await? == [1])
}

/// The days after the one that a person names are billed once, also when the desk has sold an extra before. No key may name it, no day that
/// cannot be right is taken, and once a day of the plan is billed it stays as it is.
#[tokio::test]
async fn the_day_that_a_person_gives_is_where_harbor_begins() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.came_without_a_last_billed_day(1).await?;
    w.bill().await?;
    w.until("2031-04-01", true).await?;
    w.changes(1, json!({ "kind": "add_addon", "name": "Locker", "price_minor": EXTRA, "cadence": "monthly", "until": null, "while_frozen": false })).await?;
    w.bill().await?;
    ensure!(w.took(1).await? == EXTRA, "the extra was sold in Harbor for {EXTRA}, and {} was taken", w.took(1).await?);
    ensure!(named(&w).await?, "ON NO LIST: the plan of Ada1 is on no bill, and the page names {:?}", w.nobody_knows_about().await?);

    w.a_key_may_not_say_billed_until(1, "2031-02-28").await?;
    for (day, why) in [("2031-06-30", "a day that is still to come"), ("2030-07-30", "a day long before the membership began")] {
        let said = w.a_person_says_billed_until(1, day).await?;
        ensure!(said.status == 422, "{why} was taken: {} {}", said.status, said.body);
    }
    ensure!(named(&w).await?, "nobody gave the day, and the page no longer names Ada1: {:?}", w.nobody_knows_about().await?);

    w.a_person_says_billed_until(1, "2031-02-28").await?.done()?;
    w.until_three_at_night().await?;
    ensure!(w.nobody_knows_about().await?.is_empty(), "a person said it, and the page still names {:?}", w.nobody_knows_about().await?);
    w.until("2031-05-01", true).await?;
    w.bill().await?;
    let said = w.a_person_says_billed_until(1, "2031-01-31").await?;
    ensure!(said.status == 409, "Harbor has billed the plan, and another day was taken: {} {}", said.status, said.body);
    w.until_three_at_night().await?;
    w.owes_more(1, 2 * EXTRA);
    w.is_billed_or_listed(1, 3 * PRICE + 2 * EXTRA).await?;
    w.rest().await?;
    w.proven().await
}

/// A person gave the day of two members, and the files of the old system still say nothing of it. They come for one of them before Harbor has
/// billed and for the other after that. Nobody is asked anything, the day stays, and each day after it is billed once.
#[tokio::test]
async fn a_file_that_names_no_day_leaves_the_one_that_a_person_gave() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    for n in [1, 2] {
        w.came_without_a_last_billed_day(n).await?;
        w.a_person_says_billed_until(n, "2031-02-28").await?.done()?;
        ensure!(w.times_a_day_was_said(n).await? == 1, "a person gave the day of Ada{n}, and nothing keeps who it was");
    }
    let told = w.a_file_names_another_day(1, "").await?;
    ensure!(!told, "a file names no last billed day for Ada1, whose day a person gave, and somebody is asked about it");
    w.until_three_at_night().await?;
    ensure!(w.nobody_knows_about().await?.is_empty(), "the day was given, and after a file the page names {:?}", w.nobody_knows_about().await?);
    w.bill().await?;
    w.paid_months([1; 3]).await?;

    let told = w.a_file_names_another_day(2, "").await?;
    ensure!(!told, "a file names no last billed day for Ada2, whom Harbor has billed since, and somebody is asked about it");
    w.until_three_at_night().await?;
    ensure!(w.nobody_knows_about().await?.is_empty(), "both are billed, and after a file the page names {:?}", w.nobody_knows_about().await?);
    w.until("2031-04-01", true).await?;
    w.bill().await?;
    w.paid_months([2; 3]).await?;
    for n in [1, 2] {
        ensure!(w.times_a_day_was_said(n).await? == 1, "one person gave the day of Ada{n} once, and a file changed what is kept of that");
    }
    w.rest().await?;
    w.proven().await
}
