//! Stories that take months: every kind of month, bills paid in parts, and debts somebody works on.

use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Days, NaiveDate};
use harbor_proof::bank::{Charge, Next, State};
use harbor_proof::world::{Member, PRICE, World, shopper};
use serde_json::{Value, json};

/// Lets days pass until the month begins that comes after this one.
async fn next_month(w: &mut World) -> Result<()> {
    let now = w.today()?.month();
    while w.today()?.month() == now {
        w.days(1).await?;
    }
    Ok(())
}

/// A step about a debt is refused in the morning of the day on which the next month is billed. The run leaves that card
/// alone until another day, and in the end everything is paid once.
#[tokio::test]
async fn a_step_and_a_run_on_one_day_try_a_refused_card_once() -> Result<()> {
    const LOCKER: i64 = 2_500;
    let mut w = World::open(vec![Member::card(); 2]).await?;
    w.bill().await?;
    w.until("2031-03-29", true).await?;
    w.next(1, vec![Next::Refuse("12".into()); 2]).await?;
    w.rents_a_locker(1, LOCKER).await?;
    w.charge(1, LOCKER, None).await?.done()?;
    w.until("2031-03-31", true).await?;
    let evening = w.now()?;
    w.days(1).await?;
    let step = w.ended_since(1, evening).await?;
    ensure!(step == [(State::Refused, LOCKER)], "no step was refused on this day, so this story shows nothing: {step:?}");
    w.bill().await?;
    let tries = w.ended_since(1, evening).await?;
    ensure!(tries.len() == 1, "TWICE IN A DAY: nobody asked for it, and one card was tried {} times: {tries:?}", tries.len());
    w.days(9).await?;
    w.rest().await?;
    ensure!(w.owes(1).await? == 0, "they still owe {}", w.owes(1).await?);
    w.holds().await?;
    w.proven().await
}

async fn taken_from(w: &World, n: usize) -> Result<Vec<Charge>> {
    Ok(w.book().await?.charges.into_iter().filter(|c| c.shopper == shopper(n) && c.state == State::Taken).collect())
}

/// From March to a February with 29 days, over both days on which the clocks change. The bills are
/// made on the first day of a month, on a later one and on the last one in turn.
#[tokio::test]
async fn a_year_goes_by() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    for turn in 0..12 {
        match turn % 3 {
            1 => w.days(13).await?,
            2 => {
                let today = w.today()?;
                while (w.today()? + Days::new(1)).month() == today.month() {
                    w.days(1).await?;
                }
            }
            _ => {}
        }
        w.bill().await?;
        next_month(&mut w).await?;
    }
    let ended: NaiveDate = "2032-03-01".parse()?;
    ensure!(w.today()? == ended, "the year ended on {}", w.today()?);
    for n in 0..2 {
        let months: Vec<u32> = taken_from(&w, n).await?.iter().map(|c| c.at.month()).collect();
        assert_eq!(months, [3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 1, 2], "one payment in each month");
    }
    w.proven().await
}

/// Three parts, of which the second is refused once.
#[tokio::test]
async fn a_bill_is_paid_in_parts() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    let (bill, today) = (w.bill_for(0).await?, w.today()?);
    let part = |amount: i64, days: u64| json!({ "amount_minor": amount, "due_on": today + Days::new(days) });
    let body = json!({ "parts": [part(4_300, 5), part(4_301, 10), part(PRICE - 8_601, 15)] });
    w.at_the_desk(&format!("/v1/invoices/{bill}/installments"), body).await?.done()?;
    w.days(7).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    // It ends before the next month begins.
    w.days(20).await?;
    let paid: i64 = taken_from(&w, 0).await?.iter().map(|c| c.amount).sum();
    ensure!(paid <= PRICE, "{paid} was taken for a bill of {PRICE}");
    w.proven().await
}

async fn debt(w: &World) -> Result<Value> {
    let page = w.get(&format!("/v1/billing/debts?club_id={}&limit=200", w.club)).await?;
    page["debts"].as_array().and_then(|d| d.first()).cloned().context("nobody is shown to owe anything")
}

/// Two people at the desk press on the same debt, on the day Harbor would try by itself.
#[tokio::test]
async fn a_debt_is_charged_once_whoever_asks() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    let id = debt(&w).await?["id"].as_str().unwrap_or_default().to_string();
    let path = format!("/v1/billing/debts/{id}/charge");
    let (a, b) = tokio::join!(w.at_the_desk(&path, Value::Null), w.at_the_desk(&path, Value::Null));
    a?.went()?;
    b?.went()?;
    w.days(9).await?;
    assert_eq!(taken_from(&w, 0).await?.len(), 1);
    w.proven().await
}

/// The answer to a retry is lost, and somebody pays the rest of the month at the desk.
#[tokio::test]
async fn a_debt_with_a_charge_under_way_is_left_alone() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.next(0, vec![Next::Refuse("12".into()), Next::LoseAnswer, Next::LoseAnswer, Next::LoseAnswer]).await?;
    w.bill().await?;
    let id = debt(&w).await?["id"].as_str().unwrap_or_default().to_string();
    let path = format!("/v1/billing/debts/{id}/charge");
    w.at_the_desk(&path, Value::Null).await?.went()?;
    w.at_the_desk(&path, Value::Null).await?.went()?;
    w.cash(0, PRICE).await?;
    w.nights_without_word(3).await?;
    w.days(6).await?;
    w.proven().await
}
