//! The database of an earlier day takes the place of the one that Harbor worked with. Whoever was charged in between must
//! not be charged again by itself. A person is told, sees what was asked for since, and decides when Harbor goes on.

use anyhow::{Result, ensure};
use chrono::Days;
use harbor_proof::bank::Next;
use harbor_proof::by_itself::{APRIL, MAY};
use harbor_proof::page::{Habits, OnPage};
use harbor_proof::person::Press;
use harbor_proof::reader::AtReader;
use harbor_proof::restored::Beside;
use harbor_proof::world::{Member, PRICE, World, shopper};
use serde_json::{Value, json};

const LOCKER: i64 = 2_500;
const DESK: &str = "V400m-100000001";

/// What was taken after the copy was made.
#[derive(Clone, Copy)]
enum Since {
    /// The card was refused for March, and the club's steps tried it again.
    Retry,
    /// March is paid in three parts, and this is the second.
    Part,
}

/// March is billed, and a copy is made two days later. Three days after that Harbor has taken one payment more by itself, and
/// then the copy takes the place of the database. The files and the provider know of the payment.
async fn the_copy_does_not_know(of: Since) -> Result<World> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    w.next(0, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    if let Since::Part = of {
        let (bill, today) = (w.bill_for(0).await?, w.today()?);
        let part = |amount: i64, days: u64| json!({ "amount_minor": amount, "due_on": today + Days::new(days) });
        let parts = json!({ "parts": [part(4_300, 1), part(4_301, 4), part(PRICE - 8_601, 8)] });
        w.at_the_desk(&format!("/v1/invoices/{bill}/installments"), parts).await?.done()?;
    }
    w.days(2).await?;
    w.is_copied().await?;
    let before = w.times_taken().await?;
    w.days(3).await?;
    let more = w.times_taken().await? - before;
    ensure!(more == 1, "one payment was to be taken after the copy, and there are {more}, so this story shows nothing");
    w.holds().await?;
    w.is_put_back().await?;
    Ok(w)
}

#[tokio::test]
async fn a_retry_that_was_paid_since_the_copy_is_not_made_again() -> Result<()> {
    let mut w = the_copy_does_not_know(Since::Retry).await?;
    w.it_is_said(10)?;
    w.harbor_charges_nobody(4).await?;
    w.a_person_is_told().await
}

#[tokio::test]
async fn a_part_that_was_paid_since_the_copy_is_not_charged_again() -> Result<()> {
    let mut w = the_copy_does_not_know(Since::Part).await?;
    w.it_is_said(10)?;
    w.harbor_charges_nobody(4).await?;
    w.a_person_is_told().await
}

/// No billing run was started since the copy, so nothing but this one payment says that it is older.
#[tokio::test]
async fn a_person_is_told_when_only_a_retry_was_paid_since_the_copy() -> Result<()> {
    let mut w = the_copy_does_not_know(Since::Retry).await?;
    w.it_is_said(4)?;
    w.an_hour_goes_by().await?;
    w.a_person_is_told().await
}

#[tokio::test]
async fn a_person_is_told_when_only_a_part_was_paid_since_the_copy() -> Result<()> {
    let mut w = the_copy_does_not_know(Since::Part).await?;
    w.it_is_said(4)?;
    w.an_hour_goes_by().await?;
    w.a_person_is_told().await
}

/// The copy is from before the first billing run of the club, and Harbor was installed anew around it. Nothing in it says that
/// there ever was a run. Somebody who does not know it bills the month.
#[tokio::test]
async fn a_copy_from_before_the_first_run_in_a_new_install_bills_nobody_again() -> Result<()> {
    a_copy_from_before_the_first_run(World::open(vec![Member::card(); 3]).await?).await
}

/// The same where whoever runs the server gave each install a name.
#[tokio::test]
async fn a_copy_from_before_the_first_run_in_an_install_with_a_name_bills_nobody_again() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.its_install_has_a_name().await?;
    a_copy_from_before_the_first_run(w).await
}

async fn a_copy_from_before_the_first_run(mut w: World) -> Result<()> {
    w.is_copied().await?;
    w.bill().await?;
    ensure!(w.times_taken().await? == 3, "March was to be paid by all, so this story shows nothing");
    w.is_put_back_beside(Beside::New).await?;
    w.it_is_said(6)?;
    let before = w.asked_so_far().await?;
    w.somebody_bills_the_month().await?;
    w.nobody_was_asked_since(&before, "in the first month of the new install").await?;
    w.harbor_charges_nobody(1).await?;
    w.a_person_is_told().await
}

/// The same, and nobody presses anything. A bill somebody wrote by hand was charged by the club's steps since the copy.
#[tokio::test]
async fn a_copy_from_before_the_first_run_in_a_new_install_charges_nobody_by_itself() -> Result<()> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.rents_a_locker(0, LOCKER).await?;
    w.is_copied().await?;
    for _ in 0..12 {
        if w.times_taken().await? == 0 {
            w.days(1).await?;
        }
    }
    ensure!(w.times_taken().await? == 1, "the locker was not charged by itself, so this story shows nothing");
    w.is_put_back_beside(Beside::New).await?;
    w.it_is_said(8)?;
    w.harbor_charges_nobody(3).await?;
    w.a_person_is_told().await
}

/// Harbor was installed anew around an older database, and a person let it go on. It billed a month, and then the same happens
/// once more. What the person said was about the first time.
#[tokio::test]
async fn a_second_new_install_waits_for_a_person_as_the_first_did() -> Result<()> {
    let mut w = World::that_bills_by_itself(2).await?;
    w.until_the_last_of_march().await?;
    w.is_copied().await?;
    w.is_put_back_beside(Beside::New).await?;
    w.it_is_said(50)?;
    w.is_after_the_hour_by(1).await?;
    w.nothing_starts().await?;
    w.a_person_is_told().await?;
    w.a_person_lets_it_go_on().await?;
    w.is_billed_by_itself(APRIL).await?;
    while w.today()? < "2031-04-30".parse()? {
        w.days(1).await?;
    }
    w.is_copied().await?;
    w.is_after_the_hour_of(MAY, 1).await?;
    w.is_billed_by_itself(MAY).await?;
    w.paid_months([3; 2]).await?;

    w.is_put_back_beside(Beside::New).await?;
    w.harbor_charges_nobody(1).await?;
    w.a_person_is_told().await
}

/// How staff take what a member owes.
#[derive(Clone, Copy)]
enum By {
    TheirAccount,
    TheirDebt,
    TheFrontDesk,
    Reader,
    /// Another try of a charge that was turned down without asking the bank.
    Again,
    Cash,
    /// A check at the desk, toward what they owe.
    Check,
}

/// It is the first thing that anybody does after the database was put back, so nothing else has noticed it before. They are warned, and not
/// refused, since a person can ask the member.
async fn staff_who_take_money_first_are_warned(by: By) -> Result<()> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    let reader = w.add_reader(DESK).await?;
    w.the_desk_takes_checks().await?;
    w.next(0, vec![if let By::Again = by { Next::TurnDown("905_3".into()) } else { Next::Refuse("12".into()) }]).await?;
    w.bill().await?;
    w.days(2).await?;
    let again = match by {
        By::Again => format!("/v1/billing/failures/{}", w.to_decide(0).await?[0]["payment_id"].as_str().unwrap_or_default()),
        _ => String::new(),
    };
    let once_more = Press::new(again, json!({ "action": "again", "reason": "The provider was asked" }));
    w.is_copied().await?;
    if let By::Again = by {
        w.press(&w.sign_in().await?, &once_more).await?.done()?;
    }
    w.days(3).await?;
    ensure!(w.times_taken().await? == 2, "the card was to be charged again after the copy, so this story shows nothing");
    w.is_put_back().await?;
    w.it_is_said(4)?;
    let (account, bill) = (w.account(0).to_string(), w.bill_for(0).await?);
    let press = match by {
        By::TheirAccount => Press::new("/v1/payments".into(), json!({ "account_id": account, "amount_minor": PRICE, "how": "stored", "invoice_id": bill })),
        By::TheirDebt => Press::new(format!("/v1/billing/debts/{}/charge", w.debt(0).await?["id"].as_str().unwrap_or_default()), Value::Null),
        By::TheFrontDesk => w.press_at_the_front_desk(0, PRICE).await?,
        By::Reader => {
            w.at_reader(DESK, vec![AtReader::Pays { shopper: shopper(0) }; 2]).await?;
            Press::new(format!("/v1/terminals/{reader}/payments"), json!({ "account_id": account, "amount_minor": PRICE, "invoice_id": null }))
        }
        By::Again => once_more,
        By::Cash => Press::cash(&account, PRICE),
        By::Check => w.press_check_at_the_desk(0, PRICE),
    };
    w.staff_are_warned_and_go_on(0, &press, if let By::Cash | By::Check = by { 0 } else { 1 }).await?;
    w.an_hour_goes_by().await?;
    w.a_person_is_told().await
}

#[tokio::test]
async fn staff_who_charge_a_card_after_that_are_warned_and_not_refused() -> Result<()> {
    staff_who_take_money_first_are_warned(By::TheirAccount).await
}

#[tokio::test]
async fn staff_who_charge_a_debt_after_that_are_warned_and_not_refused() -> Result<()> {
    staff_who_take_money_first_are_warned(By::TheirDebt).await
}

#[tokio::test]
async fn the_front_desk_is_warned_after_that_before_it_charges_a_card() -> Result<()> {
    staff_who_take_money_first_are_warned(By::TheFrontDesk).await
}

#[tokio::test]
async fn whoever_uses_a_card_reader_after_that_is_warned_and_not_refused() -> Result<()> {
    staff_who_take_money_first_are_warned(By::Reader).await
}

#[tokio::test]
async fn whoever_lets_a_charge_go_again_after_that_is_warned_and_not_refused() -> Result<()> {
    staff_who_take_money_first_are_warned(By::Again).await
}

/// Cash asks no provider, and they may have paid by card since the copy.
#[tokio::test]
async fn whoever_takes_cash_after_that_is_warned_and_not_refused() -> Result<()> {
    staff_who_take_money_first_are_warned(By::Cash).await
}

#[tokio::test]
async fn whoever_takes_a_check_at_the_desk_after_that_is_warned_and_not_refused() -> Result<()> {
    staff_who_take_money_first_are_warned(By::Check).await
}

/// Another program or an old page says yes in its very first press. Nobody has read anything by then, so nothing is taken.
#[tokio::test]
async fn a_yes_that_nobody_was_asked_for_after_that_takes_nothing() -> Result<()> {
    let mut w = the_copy_does_not_know(Since::Retry).await?;
    w.it_is_said(4)?;
    let before = w.asked_so_far().await?;
    let charge = Press::new("/v1/payments".into(), json!({ "account_id": w.account(0), "amount_minor": PRICE, "how": "stored", "despite_restore": true }));
    let said = w.press(&w.sign_in().await?, &charge).await?;
    w.nobody_was_asked_since(&before, "after a yes that nobody was asked for").await?;
    ensure!(said.status == 422 && said.body["field"] == "despite_restore", "nobody is asked to look first: {} {}", said.status, said.body);
    w.an_hour_goes_by().await?;
    w.a_person_is_told().await
}

/// Staff make a link to pay before anything else, and the payer opens it at once.
#[tokio::test]
async fn a_link_that_staff_make_after_that_opens_no_page() -> Result<()> {
    let mut w = the_copy_does_not_know(Since::Retry).await?;
    w.it_is_said(4)?;
    w.a_new_link_gives_no_page(0).await?;
    w.an_hour_goes_by().await?;
    w.a_person_is_told().await
}

/// The whole disk of a server was put back. Its files are as old as the database and agree with it, so whoever did it says so
/// before the server starts again, and says it twice. That is one stop, and it is there before any regular work.
#[tokio::test]
async fn a_server_that_was_put_back_on_a_disk_waits_once_somebody_says_so() -> Result<()> {
    let mut w = World::with_april_since_the_copy(3).await?;
    w.is_put_back_and_off(Beside::AsOld).await?;
    for _ in 0..2 {
        w.command(&["restored"]).await?;
    }
    w.start().await?;
    w.a_person_is_told().await?;
    w.harbor_charges_nobody(1).await?;
    w.a_person_lets_it_go_on().await?;
    w.nobody_has_to_look_any_more().await
}

/// The first member pays for a locker right after the copy was made, and the second still owes March and has a link to pay it.
/// They open the page before the copy, after it, or not yet. Gives the page and the link.
async fn a_link_from_before(opened: Option<Opened>) -> Result<(World, String, String)> {
    let mut w = World::open(vec![Member::card(); 2]).await?;
    w.next(1, vec![Next::Refuse("12".into())]).await?;
    w.bill().await?;
    let link = w.link_to_pay(1, "card", Habits::default()).await?;
    let mut page = String::new();
    if let Some(Opened::BeforeTheCopy) = opened {
        page = w.page_behind(&link).await?;
    }
    w.is_copied().await?;
    if let Some(Opened::SinceTheCopy) = opened {
        page = w.page_behind(&link).await?;
    }
    let before = w.times_taken().await?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    w.deliver().await?;
    ensure!(w.times_taken().await? == before + 1, "the locker was to be paid after the copy, so this story shows nothing");
    w.it_is_said(10)?;
    w.is_put_back().await?;
    Ok((w, page, link))
}

#[derive(Clone, Copy)]
enum Opened {
    BeforeTheCopy,
    SinceTheCopy,
}

/// A payer who wants to pay by themselves is told no until somebody has looked, and nothing about the reason.
#[tokio::test]
async fn a_payer_gets_no_new_page_and_is_not_told_why() -> Result<()> {
    let (w, _, link) = a_link_from_before(None).await?;
    w.the_payer_gets_no_page(&link).await
}

/// They had the page open and pay on it while Harbor waits for a person. The money came, so it is booked, and once.
async fn what_is_paid_on_an_open_page_is_booked_once(opened: Opened) -> Result<()> {
    let (mut w, page, _) = a_link_from_before(Some(opened)).await?;
    // Harbor closes a page an hour after it was opened.
    w.minutes(10)?;
    w.database_follows().await?;
    w.nightly().await?;
    w.a_person_is_told().await?;
    ensure!(w.on_page(&page, OnPage::Pays).await?, "the page takes no money any more, so this story shows nothing");
    w.deliver().await?;
    w.the_page_is_booked_once(1).await?;
    w.harbor_charges_nobody(2).await?;
    w.a_person_lets_it_go_on().await?;
    w.days(4).await?;
    w.the_page_is_booked_once(1).await
}

#[tokio::test]
async fn a_page_that_was_opened_before_the_copy_is_paid_and_booked_once() -> Result<()> {
    what_is_paid_on_an_open_page_is_booked_once(Opened::BeforeTheCopy).await
}

/// The database does not know this page at all.
#[tokio::test]
async fn a_page_that_was_opened_since_the_copy_is_paid_and_booked_once() -> Result<()> {
    what_is_paid_on_an_open_page_is_booked_once(Opened::SinceTheCopy).await
}
