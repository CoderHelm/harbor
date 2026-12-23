//! Stories of a club that Harbor bills and that still gets files from the system it had before. For each
//! person, plan and day, both systems together never take more than one price.

use std::time::Duration;

use anyhow::{Result, ensure};
use harbor_proof::again::Step::{CardRefuses, Load, NextMonth, Nights, Run, RunAfterLoad, RunDuringLoad, SaysSame};
use harbor_proof::again::{Club, File, LastDay, Numbers, Step, clubs, told};

const TRUE: File = File::TRUE;

fn number(name: &str, usual: u64) -> u64 {
    std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(usual)
}

/// Tells several clubs to their end, so that one that is wrong hides no other.
async fn each(ways: &[&[Step]]) -> Result<()> {
    let mut wrong = Vec::new();
    for steps in ways {
        if let Err(e) = told(steps).await {
            wrong.push(format!("{e:#}"));
        }
    }
    ensure!(wrong.is_empty(), "{} of {} ways are wrong.\n{}", wrong.len(), ways.len(), wrong.join("\n"));
    Ok(())
}

/// Nothing is wrong with these files, so everybody pays every month exactly once.
#[tokio::test]
async fn the_same_files_change_nothing_however_often_they_come() -> Result<()> {
    let mut club = Club::open(TRUE).await?;
    club.lives(&[Load(TRUE), Run, Load(TRUE.overwrites()), NextMonth, Load(TRUE), Run, Load(TRUE.overwrites()), Run, Nights(1)]).await?;
    club.paid_each_month_once().await?;
    club.proven().await
}

#[tokio::test]
async fn files_from_before_the_month_was_billed_come_before_the_first_run() -> Result<()> {
    let old = TRUE.day(LastDay::Earlier);
    each(&[&[Load(old), Run], &[Load(old.overwrites()), Run], &[Load(old), Load(TRUE), Run]]).await
}

/// From then on both numbers are one membership, also when the old one or a third one comes.
#[tokio::test]
async fn a_person_says_that_another_number_is_the_same_membership() -> Result<()> {
    let (new, newer) = (TRUE.numbers(Numbers::New(1)), TRUE.numbers(Numbers::New(2)));
    let child = TRUE.numbers(Numbers::NewForOneChild(3));
    each(&[
        &[Load(new), SaysSame, Run, NextMonth, Run],
        &[Run, Load(new), SaysSame, Run],
        &[Run, Load(new.day(LastDay::Earlier).overwrites()), SaysSame, Run],
        &[Run, Load(new.day(LastDay::Missing).overwrites()), SaysSame, Run],
        &[Run, Load(new.overwrites()), SaysSame, Load(TRUE.overwrites()), Run, NextMonth, Run],
        &[Run, Load(new), SaysSame, Load(newer), SaysSame, NextMonth, Run],
        &[Run, Load(child), SaysSame, Load(child.overwrites()), NextMonth, Run],
    ])
    .await
}

/// Then only the last day could tell Harbor that the month was billed.
#[tokio::test]
async fn old_files_that_name_no_payments_come_before_the_first_run() -> Result<()> {
    let old = TRUE.without_payments().day(LastDay::Earlier);
    let older = TRUE.without_payments().day(LastDay::LongAgo);
    each(&[&[Load(old), Run], &[Load(old.overwrites()), Run], &[Load(older), Run], &[Load(older), NextMonth, Run]]).await
}

#[tokio::test]
async fn old_files_that_name_no_payments_come_after_a_run() -> Result<()> {
    let old = TRUE.without_payments().day(LastDay::Earlier);
    let older = TRUE.without_payments().day(LastDay::LongAgo);
    each(&[
        &[Run, Load(old), Run],
        &[Run, Load(old.overwrites()), Run],
        &[Run, Load(older.overwrites()), Run],
        &[NextMonth, Run, Load(older.overwrites()), Run],
    ])
    .await
}

#[tokio::test]
async fn files_without_a_last_day_come_before_the_first_run() -> Result<()> {
    let none = TRUE.day(LastDay::Missing);
    each(&[&[Load(none), Run], &[Load(none.overwrites()), Run], &[Load(none), NextMonth, Run]]).await
}

#[tokio::test]
async fn files_from_before_the_month_was_billed_come_after_a_run() -> Result<()> {
    let old = TRUE.day(LastDay::Earlier);
    each(&[&[Run, Load(old), Run], &[Run, Load(old.overwrites()), Run], &[NextMonth, Run, Load(old.overwrites()), Run]]).await
}

#[tokio::test]
async fn files_without_a_last_day_come_after_a_run() -> Result<()> {
    let none = TRUE.day(LastDay::Missing);
    each(&[&[Run, Load(none), Run], &[Run, Load(none.overwrites()), Run], &[NextMonth, Run, Load(none.overwrites()), Run]]).await
}

#[tokio::test]
async fn memberships_come_under_other_numbers_before_the_first_run() -> Result<()> {
    let new = TRUE.numbers(Numbers::New(1));
    each(&[&[Load(new), Run], &[Load(new.day(LastDay::Earlier)), Run], &[Load(new), NextMonth, Run]]).await
}

#[tokio::test]
async fn memberships_come_under_other_numbers_after_a_run() -> Result<()> {
    let new = TRUE.numbers(Numbers::New(1));
    each(&[
        &[Run, Load(new), NextMonth, Run],
        &[Run, Load(new.day(LastDay::Earlier)), Run],
        &[NextMonth, Run, Load(new.day(LastDay::Missing)), Run],
        &[NextMonth, Run, Load(new), Load(new.numbers(Numbers::New(2))), Run],
    ])
    .await
}

/// The other child holds the same plan and is paid for by the same card, so only the person tells them apart.
#[tokio::test]
async fn one_of_two_children_comes_under_another_number() -> Result<()> {
    let one = TRUE.numbers(Numbers::NewForOneChild(1));
    each(&[&[Run, Load(one), NextMonth, Run], &[NextMonth, Run, Load(one), Run], &[Run, Load(one.day(LastDay::Earlier).overwrites()), Run]]).await
}

#[tokio::test]
async fn a_freeze_comes_with_files_that_are_wrong() -> Result<()> {
    let frozen = TRUE.frozen();
    each(&[
        &[Run, Load(frozen), Run, NextMonth, Run],
        &[Run, Load(frozen.day(LastDay::Earlier).overwrites()), Run, Load(TRUE.overwrites()), NextMonth, Run],
        &[Load(frozen.numbers(Numbers::New(1))), Run, NextMonth, Run],
    ])
    .await
}

/// Harbor asks for the money again some days later, and the files came in between.
#[tokio::test]
async fn files_come_between_a_refusal_and_the_next_try() -> Result<()> {
    each(&[
        &[NextMonth, CardRefuses, Run, Load(TRUE.day(LastDay::Earlier).overwrites()), Nights(6), Run],
        &[NextMonth, CardRefuses, Run, Load(TRUE.numbers(Numbers::New(1))), Nights(6), Run],
    ])
    .await
}

#[tokio::test]
async fn files_come_while_a_run_is_going_on() -> Result<()> {
    let old = TRUE.day(LastDay::Earlier).overwrites();
    let new = TRUE.numbers(Numbers::New(1));
    each(&[
        &[RunAfterLoad(old), Run],
        &[NextMonth, RunAfterLoad(new), Run],
        &[RunDuringLoad(old), Run],
        &[NextMonth, RunDuringLoad(old), Run],
        &[NextMonth, RunDuringLoad(new), Run],
    ])
    .await
}

/// Each of three files and a run in every order, and the month is billed once more at the end.
#[tokio::test]
async fn three_files_and_a_run_come_in_every_order() -> Result<()> {
    let what = [Load(TRUE.day(LastDay::Earlier).overwrites()), Load(TRUE.numbers(Numbers::New(1))), Load(TRUE.overwrites()), Run];
    let mut ways = Vec::new();
    for a in 0..4 {
        for b in (0..4).filter(|b| *b != a) {
            for c in (0..4).filter(|c| ![a, b].contains(c)) {
                ways.push(vec![what[a], what[b], what[c], what[6 - a - b - c], Run]);
            }
        }
    }
    let ways: Vec<&[Step]> = ways.iter().map(Vec::as_slice).collect();
    each(&ways).await
}

/// `PROOF_SEED=<seed> PROOF_WORLDS=1` shows one again.
#[tokio::test]
async fn orders_nobody_has_seen() -> Result<()> {
    let first = number("PROOF_SEED", 1_000);
    clubs(first..first + number("PROOF_WORLDS", 3), Duration::from_secs(number("PROOF_PATIENCE", 90))).await
}
