//! After the database of an earlier day was put back, a person sees every payment since then that nobody knows the end of.
//! Harbor charges nobody whose payment is on that list, and what was paid is booked once, whoever says so.

use anyhow::{Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::by_itself::APRIL;
use harbor_proof::world::{Member, World};

/// More than one page of any list holds.
const MANY: usize = 130;

/// This provider cannot be asked, so a person looks each payment up. Until then its payer is charged nothing, also after the
/// rest goes on.
async fn a_person_answers(members: usize) -> Result<()> {
    let mut w = World::with_april_since_the_copy(members).await?;
    w.is_put_back().await?;
    w.nothing_starts().await?;
    w.a_person_is_told().await?;
    let all: Vec<usize> = (0..members).collect();
    w.the_list_names(&all).await?;
    w.a_person_lets_it_go_on().await?;
    w.days(2).await?;
    let taken = w.times_taken().await?;
    ensure!(taken == 2 * members, "CHARGED AGAIN while nobody knew whether they had paid: {taken} payments for two months of {members}");
    w.a_person_answers_for_all().await?;
    w.days(2).await?;
    w.all_paid_once(2).await?;
    w.holds().await
}

#[tokio::test]
async fn who_was_charged_since_the_copy_is_on_a_list_until_a_person_answers() -> Result<()> {
    a_person_answers(3).await
}

#[tokio::test]
async fn nobody_of_many_is_missing_on_the_list() -> Result<()> {
    a_person_answers(MANY).await
}

/// This provider lists what it took, so nobody has to look anything up.
async fn the_provider_says_it(members: usize) -> Result<()> {
    let mut w = World::with_april_since_the_copy_at_stripe(members).await?;
    w.is_put_back().await?;
    w.nothing_starts().await?;
    w.a_person_is_told().await?;
    w.the_list_names(&[]).await?;
    w.a_person_lets_it_go_on().await?;
    w.days(2).await?;
    w.all_paid_once(2).await?;
    w.holds().await
}

#[tokio::test]
async fn what_the_provider_lists_is_booked_once_at_stripe() -> Result<()> {
    the_provider_says_it(3).await
}

#[tokio::test]
async fn what_the_provider_lists_on_several_pages_is_booked_once_at_stripe() -> Result<()> {
    the_provider_says_it(MANY).await
}

/// One charge of April got lost on its way. Somebody looks it up and says so, and only then is it asked for, once.
#[tokio::test]
async fn a_charge_that_never_arrived_is_made_once_after_a_person_says_so() -> Result<()> {
    let mut w = World::that_bills_by_itself(2).await?;
    w.until_the_last_of_march().await?;
    w.is_copied().await?;
    w.charges_are_lost(0, true).await?;
    w.is_after_the_hour_by(1).await?;
    w.is_billed_by_itself(APRIL).await?;
    ensure!((w.times_taken_from(0).await?, w.times_taken_from(1).await?) == (1, 2), "one charge was to get lost, so this story shows nothing");
    w.it_is_said(12)?;
    w.is_put_back().await?;
    w.charges_are_lost(0, false).await?;
    w.harbor_charges_nobody(1).await?;
    w.the_list_names(&[0, 1]).await?;
    w.a_person_answers_for_all().await?;
    w.a_person_lets_it_go_on().await?;
    w.days(2).await?;
    w.all_paid_once(2).await?;
    w.holds().await
}

/// The provider refuses to say anything for a while. Nobody can let Harbor go on before its list was read.
#[tokio::test]
async fn nobody_goes_on_before_the_list_was_read_at_stripe() -> Result<()> {
    let mut w = World::open_with_stripe(vec![Member::card(); 2]).await?;
    w.bill().await?;
    w.is_copied().await?;
    let locker = w.rents_a_locker(0, 2_500).await?;
    w.charge(0, 2_500, Some(&locker)).await?.done()?;
    w.deliver().await?;
    w.it_is_said(12)?;
    w.bank(Event::KeysRefused(true)).await?;
    w.is_put_back().await?;
    w.regular_work().await?;
    w.nobody_can_let_it_go_on().await?;
    w.bank(Event::KeysRefused(false)).await?;
    w.a_person_lets_it_go_on().await?;
    ensure!(w.times_taken_from(0).await? == 2, "nobody pressed anything, and the card was charged");
    let paid = w.payments(0).await?.iter().filter(|p| p["state"] == "paid").count();
    ensure!(paid == 2, "the provider took two payments, and Harbor has {paid}");
    Ok(())
}
