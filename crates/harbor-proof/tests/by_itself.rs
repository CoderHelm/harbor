//! Stories of a club that Harbor bills by itself. Nobody starts a run in them: the hour comes, and everybody is
//! charged once.

use anyhow::{Result, ensure};
use harbor_proof::bank::Next;
use harbor_proof::by_itself::{APRIL, MAY, stays_so};
use harbor_proof::world::{Member, World, string};

#[tokio::test]
async fn a_month_begins_at_its_hour_and_the_next_one_after_it() -> Result<()> {
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    let ahead = w.is_worked_out_ahead().await?;
    w.is_after_the_hour_by(-15).await?;
    w.nothing_starts().await?;
    w.paid_months([1; 3]).await?;

    w.is_after_the_hour_by(1).await?;
    let run = w.is_billed_by_itself(APRIL).await?;
    let mut billed = Vec::new();
    for n in 0..3 {
        let item = w.in_run(&string(&run, "/id"), n).await?;
        billed.push((string(&item, "/account_id"), item["total_minor"].as_i64().unwrap_or_default()));
    }
    billed.sort();
    ensure!(billed == ahead, "nothing changed, and Harbor billed {billed:?} after it had shown {ahead:?}");
    w.paid_months([2; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    w.holds().await?;

    while w.today()? < MAY.parse()? {
        w.days(1).await?;
    }
    w.is_billed_by_itself(MAY).await?;
    w.each_month_once(MAY, 3, 3).await?;
    stays_so(w, [3; 3]).await
}

#[tokio::test]
async fn nobody_decided_and_a_key_cannot_so_no_month_begins() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.bill().await?;
    w.a_key_may_not_switch_it_on().await?;
    w.until_the_last_of_march().await?;
    w.is_after_the_hour_by(1).await?;
    w.nothing_starts().await?;
    ensure!(w.runs_by_itself(APRIL).await?.is_empty(), "nobody decided, and Harbor worked a month out by itself");
    stays_so(w, [1; 3]).await
}

#[tokio::test]
async fn one_card_is_declined_and_the_others_are_charged() -> Result<()> {
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    w.next(1, vec![Next::Refuse("12".into())]).await?;
    w.is_after_the_hour_by(1).await?;
    w.is_billed_by_itself(APRIL).await?;
    w.paid_months([2, 1, 2]).await?;
    w.debt(1).await?;
    w.holds().await?;
    w.days(9).await?;
    w.paid_months([2; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    stays_so(w, [2; 3]).await
}

#[tokio::test]
async fn a_person_starts_the_month_in_the_moment_in_which_harbor_does() -> Result<()> {
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    w.is_worked_out_ahead().await?;
    let ahead = w.runs_by_itself(APRIL).await?;
    let [run] = ahead.as_slice() else { anyhow::bail!("April is worked out once, and there are {ahead:?}") };
    w.is_after_the_hour_by(1).await?;
    w.two_look_at_once().await?;
    let said = w.is_told_after_start(run).await?;
    ensure!([200, 409, 412].contains(&said), "a person pressed Start, and was answered {said}");
    w.is_billed_by_somebody(APRIL).await?;
    w.paid_months([2; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    stays_so(w, [2; 3]).await
}
