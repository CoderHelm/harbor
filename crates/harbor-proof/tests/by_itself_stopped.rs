//! Harbor stops or is down while a month that nobody started is billed, and goes on by itself.

use anyhow::Result;
use harbor_proof::by_itself::{APRIL, stays_so};
use harbor_proof::stopped::Saving;
use harbor_proof::world::World;

async fn is_stopped_while_saving(what: Saving) -> Result<()> {
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    w.stops_at_the_hour_while_saving(what).await?;
    w.is_billed_by_itself(APRIL).await?;
    w.paid_months([2; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    stays_so(w, [2; 3]).await
}

#[tokio::test]
async fn harbor_stops_before_a_bill_is_saved_and_goes_on_by_itself() -> Result<()> {
    is_stopped_while_saving(Saving::Bill).await
}

#[tokio::test]
async fn harbor_stops_before_a_charge_is_saved_and_goes_on_by_itself() -> Result<()> {
    is_stopped_while_saving(Saving::Charge).await
}

/// The provider has taken the money by then, and Harbor did not write it down.
#[tokio::test]
async fn harbor_stops_before_a_payment_is_saved_and_goes_on_by_itself() -> Result<()> {
    is_stopped_while_saving(Saving::Paid).await
}

/// Harbor writes down beside the database what a month asked for. Half of that must not be there afterwards, or the month never
/// comes to its end.
#[tokio::test]
async fn a_month_goes_on_after_the_power_was_cut_while_it_was_written_down() -> Result<()> {
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    w.stops_at_the_hour_while_writing_it_down().await?;
    w.is_billed_by_itself(APRIL).await?;
    w.paid_months([2; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    stays_so(w, [2; 3]).await
}

/// Nothing of Harbor ran at the hour, and then two of them start in the same moment.
#[tokio::test]
async fn harbor_was_down_over_the_hour_and_two_begin_at_once() -> Result<()> {
    let mut w = World::that_bills_by_itself(3).await?;
    w.until_the_last_of_march().await?;
    w.power_cut().await?;
    w.is_after_the_hour_by(9 * 60).await?;
    w.start().await?;
    w.two_look_at_once().await?;
    w.is_billed_by_itself(APRIL).await?;
    w.two_look_at_once().await?;
    w.paid_months([2; 3]).await?;
    w.each_month_once(APRIL, 3, 2).await?;
    stays_so(w, [2; 3]).await
}
