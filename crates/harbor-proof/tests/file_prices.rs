//! Files that change what a membership costs after Harbor has billed it. A price from a file never reaches back into days
//! that are billed: nothing is taken or given back for them.

use anyhow::{Context, Result, ensure};
use harbor_proof::file_parts::{AGREED, Bill};
use harbor_proof::plain::part;
use harbor_proof::world::{Member, PRICE, World, YEAR, list};
use serde_json::{Value, json};

type Files = Vec<(&'static str, String)>;

/// The bill two of them share, with March billed and paid at 129.00.
async fn march_is_billed() -> Result<(World, [i64; 3])> {
    let mut w = World::with_a_shared_bill().await?;
    w.bill().await?;
    let march = AGREED.owes(true);
    w.everybody_paid(march).await?;
    Ok((w, march))
}

fn about_the_second(asked: &[Value]) -> Result<&Value> {
    asked.iter().find(|a| a["number"] == "M1").with_context(|| format!("NOBODY IS ASKED about the membership the files change: {asked:?}"))
}

/// A yes to another price counts from April on, and March stays as it was billed.
async fn holds_from_the_first_day_that_is_not_billed(price: i64) -> Result<()> {
    let (w, march) = march_is_billed().await?;
    let next = Bill { price, ..AGREED };
    let asked = w.agrees_after_a_bill(w.files_with(&next)?).await?;
    let question = about_the_second(&asked)?;
    ensure!(question["price_from"] == "2031-04-01", "THE QUESTION DOES NOT SAY from which day the price counts: {question}");
    w.months_are_billed(march, &[next.owes(false); 2]).await
}

#[tokio::test]
async fn a_higher_price_takes_nothing_for_days_that_are_billed() -> Result<()> {
    holds_from_the_first_day_that_is_not_billed(13_900).await
}

#[tokio::test]
async fn a_lower_price_gives_nothing_back_for_days_that_are_billed() -> Result<()> {
    holds_from_the_first_day_that_is_not_billed(11_900).await
}

/// The bill as it was, and another price for a while.
fn with_a_price_for(w: &World, from: &str, to: &str, price: &str) -> Result<Files> {
    let mut files = w.files_with(&AGREED)?;
    files.push(("price_changes.csv", format!("id,membership_id,starts_on,ends_on,amount,currency,reason\nC1,M1,{from},{to},{price},USD,Agreed\n")));
    Ok(files)
}

/// It begins on the tenth of March, which is billed, and ends with April. April costs less, and nothing else does.
#[tokio::test]
async fn a_price_for_a_while_begins_after_the_days_that_are_billed() -> Result<()> {
    let (w, march) = march_is_billed().await?;
    let asked = w.agrees_after_a_bill(with_a_price_for(&w, "2031-03-10", "2031-04-30", "119.00")?).await?;
    let question = about_the_second(&asked)?;
    let changes = question["differs"].to_string();
    ensure!(changes.contains("2031-03-10") && changes.contains("2031-04-01"), "THE QUESTION DOES NOT NAME both days: {question}");
    w.months_are_billed(march, &[Bill { price: 11_900, ..AGREED }.owes(false), AGREED.owes(false)]).await
}

/// All of its days are billed. It is refused where a person sees it, and nobody pays less or more.
#[tokio::test]
async fn a_price_for_days_that_are_all_billed_is_refused() -> Result<()> {
    let (w, march) = march_is_billed().await?;
    let (path, _) = w.files_win(with_a_price_for(&w, "2031-03-10", "2031-03-20", "99.00")?).await?;
    let refused = w.get(&format!("{path}/problems?file=price_changes")).await?;
    let told = list(&refused).iter().any(|p| p["severity"] == "refused" && p["column"] == "ends_on");
    w.months_are_billed(march, &[AGREED.owes(false)]).await?;
    ensure!(told, "NOBODY IS TOLD that this price came too late: {refused}");
    Ok(())
}

/// The system the files come from knows nothing of the month that Harbor billed. Its row is refused where a person sees it, and brings no
/// other price.
#[tokio::test]
async fn files_that_do_not_know_harbors_bill_change_nothing() -> Result<()> {
    let (w, march) = march_is_billed().await?;
    let (path, asked) = w.files_win_as_they_are(w.files_with(&Bill { price: 13_900, ..AGREED })?).await?;
    let refused = w.get(&format!("{path}/problems?file=memberships")).await?;
    let told = list(&refused).iter().any(|p| p["severity"] == "refused" && p["column"] == "billed_through" && p["old_id"] == "M1");
    w.months_are_billed(march, &[AGREED.owes(false)]).await?;
    ensure!(told && asked.is_empty(), "NOBODY IS TOLD why the other price did not come: {refused} {asked:?}");
    Ok(())
}

/// Somebody was asked in March and says yes once April is billed too. That yes was about April, so it brings nothing, and they are
/// asked again about May.
#[tokio::test]
async fn a_yes_that_comes_after_the_next_bill_brings_nothing() -> Result<()> {
    let (mut w, march) = march_is_billed().await?;
    let next = Bill { price: 13_900, ..AGREED };
    let (path, asked) = w.files_win(w.files_with(&next)?).await?;
    about_the_second(&asked)?;
    w.until("2031-04-02", true).await?;
    w.bill().await?;
    let april = [0, 1, 2].map(|n| march[n] + AGREED.owes(false)[n]);
    w.everybody_paid(april).await?;
    let said = w.says_yes_to(&path, &asked).await?;
    ensure!(said.status < 300 || said.status == 409, "the late yes was answered {}: {}", said.status, said.body);
    let (path, again) = w.files_win(w.files_with(&next)?).await?;
    let question = about_the_second(&again).context("a yes about April was taken for May")?;
    ensure!(question["price_from"] == "2031-05-01", "THE QUESTION DOES NOT SAY that April is billed by now: {question}");
    w.says_yes_to(&path, &again).await?.done()?;
    let (_, left) = w.files_win(w.files_with(&next)?).await?;
    ensure!(left.is_empty(), "ASKED AGAIN about what somebody has answered: {left:?}");
    w.months_are_billed(april, &[next.owes(false)]).await
}

/// Harbor has billed the membership, so a file can no longer say what it is, who pays it or when it began. A yes is refused, and all
/// is billed as before.
#[tokio::test]
async fn a_file_changes_only_the_price_of_a_billed_membership() -> Result<()> {
    const ROW: &str = "\nM1,L1,C1,P1,active,2030-08-01,2031-02-28,129.00,USD\n";
    let mut w = World::with_three_payers().await?;
    w.harbor_charges_everybody().await?;
    w.bill().await?;
    w.everybody_paid([PRICE; 3]).await?;
    for (what, row) in [
        ("payer", "L1,C1,P2,active,2030-08-01,2031-02-28,129.00,USD"),
        ("plan", "L2,C1,P1,active,2030-08-01,2031-02-28,129.00,USD"),
        ("cadence", "L3,C1,P1,active,2030-08-01,2031-02-28,129.00,USD"),
        ("currency", "L1,C1,P1,active,2030-08-01,2031-02-28,129.00,EUR"),
        ("first day", "L1,C1,P1,active,2030-09-01,2031-02-28,129.00,USD"),
    ] {
        let (path, asked) = w.files_win(w.own_files_with(ROW, &format!("\nM1,{row}\n"))?).await?;
        let question = about_the_second(&asked).with_context(|| format!("another {what}"))?;
        let said = w.says_yes_to(&path, &asked).await?;
        ensure!(said.status == 409, "A FILE CHANGED the {what} of a billed membership: {} {}", said.status, said.body);
        ensure!(!question["cannot"].is_null(), "THE QUESTION DOES NOT SAY that the {what} cannot change: {question}");
    }
    w.months_are_billed([PRICE; 3], &[[PRICE; 3]]).await
}

/// A year is billed ahead. The file has another price in its first month, and it counts from the next year on.
#[tokio::test]
async fn a_year_that_is_billed_keeps_its_price() -> Result<()> {
    const NEXT: i64 = 130_000;
    let mut w = World::open(vec![Member::card(), Member::by_the_year(), Member::card()]).await?;
    w.harbor_charges_everybody().await?;
    w.bill().await?;
    let paid = [PRICE, YEAR, PRICE];
    w.everybody_paid(paid).await?;
    let asked = w.agrees_after_a_bill(w.own_files_with(",1200.00,USD\n", ",1300.00,USD\n")?).await?;
    let question = about_the_second(&asked)?;
    ensure!(question["price_from"] == "2032-03-01", "THE QUESTION DOES NOT SAY from which day the price counts: {question}");
    w.shows_every_night_until("2031-03-14", 1, NEXT).await?;
    // The next year is billed once the first keys have run out.
    w.makes_its_keys().await?;
    let mut months = vec![[PRICE, 0, PRICE]; 11];
    months.push([PRICE, NEXT, PRICE]);
    w.months_are_billed(paid, &months).await
}

/// March and April are billed when a file brings another price. It counts from May on, and no night in between loses it.
#[tokio::test]
async fn a_month_that_is_billed_ahead_keeps_its_price() -> Result<()> {
    let (mut w, march) = march_is_billed().await?;
    w.days(1).await?;
    w.bill_month("2031-04-01".parse()?).await?;
    let both = [0, 1, 2].map(|n| march[n] + AGREED.owes(false)[n]);
    w.everybody_paid(both).await?;
    let next = Bill { price: 13_900, ..AGREED };
    let asked = w.agrees_after_a_bill(w.files_with(&next)?).await?;
    let question = about_the_second(&asked)?;
    ensure!(question["price_from"] == "2031-05-01", "THE QUESTION DOES NOT SAY from which day the price counts: {question}");
    w.shows_every_night_until("2031-04-15", 1, next.price).await?;
    w.months_are_billed(both, &[next.owes(false); 2]).await
}

/// March was billed at 129.00, and a file has 139.00 from April on. Then somebody freezes the end of March, which gives back what
/// those days cost at the old price.
#[tokio::test]
async fn a_freeze_of_billed_days_gives_back_what_they_cost() -> Result<()> {
    let (mut w, march) = march_is_billed().await?;
    let next = Bill { price: 13_900, ..AGREED };
    about_the_second(&w.agrees_after_a_bill(w.files_with(&next)?).await?)?;
    w.days(16).await?;
    let away = json!({ "kind": "freeze", "freeze_kind": "medical", "on": "2031-03-17", "until": "2031-03-31", "fee_minor": 0, "paper_seen": true });
    w.changes(1, away).await?;
    let mut april = next.owes(false);
    april[1] -= PRICE - part(PRICE, 16, 31);
    w.months_are_billed(march, &[april, next.owes(false)]).await
}
