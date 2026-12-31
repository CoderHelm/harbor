//! What the night puts right, and a database that was put back, beside a month that Harbor bills by itself.

use anyhow::{Result, ensure};
use harbor_proof::by_itself::{APRIL, LISTS, a_month_waits_for_a_person, a_person_starts_it, stays_so};
use harbor_proof::stopped::Saving;
use harbor_proof::world::{World, causes, causes_between, string};
use serde_json::{Value, json};

/// The night looks whether the list of open invoices is right while a run waits. March is paid, and the list says it is not.
#[tokio::test]
async fn the_list_of_open_invoices_is_mended_while_a_run_waits() -> Result<()> {
    causes(LISTS, 1)?;
    // That night somebody is told once more that April waits for a person.
    causes("work that should be done is not", 1)?;
    let (w, run) = a_month_waits_for_a_person().await?;
    w.the_list_goes_wrong(1).await?;
    w.the_night_mends_the_list_beside(&run, "ready").await?;
    w.paid_months([1; 3]).await?;
    a_person_starts_it(w, &run).await
}

/// The same while a month that Harbor began by itself is under way. Two are charged, and the third is tried again.
#[tokio::test]
async fn the_list_of_open_invoices_is_mended_while_a_run_is_under_way() -> Result<()> {
    causes(LISTS, 1)?;
    causes_between("this story refuses it", 1, 12)?;
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    w.refuses(Saving::Bill, 1).await?;
    w.is_after_the_hour_by(1).await?;
    let run = w.is_under_way(APRIL).await?;
    w.the_list_goes_wrong(1).await?;
    w.the_night_mends_the_list_beside(&run, "running").await?;
    w.paid_months([2, 1, 2]).await?;
    w.refuses_nothing().await?;
    w.comes_to_its_end(&run).await?;
    w.is_billed_by_itself(APRIL).await?;
    w.paid_months([2; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    stays_so(w, [2; 3]).await
}

/// The month was charged, and then the database of the day before took its place. It knows nothing of the charges.
#[tokio::test]
async fn an_older_database_is_put_back_and_nobody_is_charged_again() -> Result<()> {
    causes_between("The database was put back to an earlier state", 1, 3)?;
    // The day after that somebody is told once that April is not billed, and each night that the paused run still waits.
    causes("The day of this month has passed", 1)?;
    causes("work that should be done is not", 2)?;
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    w.is_worked_out_ahead().await?;
    w.is_copied().await?;
    w.is_after_the_hour_by(1).await?;
    w.is_billed_by_itself(APRIL).await?;
    w.paid_months([2; 3]).await?;

    w.is_put_back().await?;
    ensure!(w.bills_of(0).await? == 1, "the database still knows April, so this story shows nothing");
    w.nothing_starts().await?;
    w.paid_months([2; 3]).await?;
    let now = w.about_by_itself().await?;
    ensure!(!now["paused_at"].is_null() && string(&now, "/paused_why").contains("Compare the payments"), "nobody is told what happened: {now}");

    // A person who does not know it starts the month that waits there.
    let waits: Vec<Value> = w.runs_by_itself(APRIL).await?;
    let Some(run) = waits.iter().find(|r| r["state"] == "ready") else { anyhow::bail!("April was worked out before the copy, and there is {waits:?}") };
    w.act(&string(run, "/id"), json!({ "action": "start" })).await?;
    w.run_in(&string(run, "/id"), &["paused"]).await?;
    w.days(2).await?;
    w.paid_months([2; 3]).await
}
