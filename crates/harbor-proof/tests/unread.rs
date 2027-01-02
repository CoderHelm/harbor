//! Somebody lets go of a payment while notices wait that Harbor can't read. One that names the payment stops everybody until it is read.
//! One that names none may be made up by anybody, so it stops only the first press of a person, and Harbor by itself waits.
//! `PROOF_PATH=aws` runs these, since a server keeps no notice that it can't read.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::State;
use harbor_proof::page::{Habits, OnPage};
use harbor_proof::person::{Person, Press};
use harbor_proof::reader::AtReader;
use harbor_proof::world::{Member, NOTICE_KEY, PRICE, Reply, World, shopper};
use serde_json::{Value, json};

const LOCKER: i64 = 2_500;
const TOWELS: i64 = 1_700;
const DESK: &str = "V400m-100000001";
const OPEN: Habits = Habits { shows_begun: true, remembers_begun: true };

async fn club() -> Result<Option<World>> {
    if std::env::var("PROOF_PATH").is_err() {
        eprintln!("this story is about the functions, and is run with PROOF_PATH=aws");
        return Ok(None);
    }
    let mut w = World::open(vec![Member::card(), Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    Ok(Some(w))
}

fn id(v: &Value) -> Result<String> {
    v["id"].as_str().map(Into::into).with_context(|| format!("this has no number: {v}"))
}

/// What was taken from the first member. The second one only keeps the club going.
async fn taken(w: &World) -> Result<i64> {
    Ok(w.book().await?.charges.iter().filter(|c| c.state == State::Taken && c.shopper != shopper(1)).map(|c| c.amount).sum())
}

/// The right key is entered, and the club goes on: somebody else pays for a locker. So Harbor has a question to the provider.
async fn the_key_is_right_and_another_pays(w: &mut World) -> Result<()> {
    w.enters_notice_key(true).await?;
    let bill = w.rents_a_locker(1, TOWELS).await?;
    w.charge(1, TOWELS, Some(&bill)).await?.done()?;
    w.deliver().await?;
    for _ in 0..3 {
        w.an_hour_goes_by().await?;
    }
    ensure!(w.unread()? == 0, "the key is right, somebody else has paid, and {} notices still wait unread", w.unread()?);
    Ok(())
}

/// Something is charged, and no answer ever comes. A day later it can no longer be on its way. Whether the provider took it is `arrives`.
async fn hangs(w: &mut World, amount: i64, arrives: bool) -> Result<String> {
    let bill = w.rents_a_locker(0, amount).await?;
    let before = taken(w).await?;
    w.goes_silent(0, arrives).await?;
    let payment = id(&w.charge(0, amount, Some(&bill)).await?.done()?)?;
    w.until_asked_to_the_end(&payment).await?;
    w.nights_without_word(1).await?;
    w.minutes(6)?;
    w.speaks(0).await?;
    ensure!(w.is_open(&payment).await?, "the payment has an end, so this story shows nothing");
    ensure!(taken(w).await? - before == if arrives { amount } else { 0 }, "the provider did something else than this story says");
    Ok(payment)
}

/// The same press, by somebody who says that they have looked at the provider.
fn despite(mut body: Value, path: &str) -> Press {
    body["despite_unread"] = true.into();
    Press::new(path.into(), body)
}

fn let_go_despite(payment: &str) -> Press {
    despite(json!({ "looked_there": true, "reason": "It is not in the provider's records" }), &format!("/v1/payments/{payment}/let-go"))
}

fn asks_to_look(said: &Reply) -> Result<()> {
    ensure!(
        said.status == 422 && said.body["field"] == "despite_unread",
        "{} was to ask for a look at the provider first: {} {}",
        said.to,
        said.status,
        said.body
    );
    Ok(())
}

fn stands(said: &Reply) -> Result<()> {
    ensure!(
        said.status == 409 && said.body["type"] == "notices_wait",
        "a notice names the payment, and {} was answered {}: {}",
        said.to,
        said.status,
        said.body
    );
    Ok(())
}

async fn allows(w: &World, who: &Person, payment: &str) -> Result<()> {
    let allow = Press::new(format!("/v1/billing/failures/{payment}"), json!({ "action": "allow", "reason": "They did not pay" }));
    w.press(who, &allow).await?.done().map(drop)
}

/// The provider never had the payment, and somebody made a notice up. A key does not get past it, and neither does whoever signed in too long
/// ago. A person who looked does, and Activity says so. Harbor by itself goes on waiting, and then the locker is paid once.
#[tokio::test]
async fn a_made_up_notice_stops_only_the_first_press() -> Result<()> {
    let Some(mut w) = club().await? else { return Ok(()) };
    let payment = hangs(&mut w, LOCKER, false).await?;
    w.a_stranger_sends_a_notice().await?;

    let key = w.key(&["billing.read", "billing.write", "settings.manage"]).await?;
    w.refused_to_a_key(&key, &let_go_despite(&payment)).await?;
    let who = w.sign_in().await?;
    asks_to_look(&w.press(&who, &Press::let_go(&payment)).await?)?;
    ensure!(w.is_open(&payment).await?, "it was refused, and Harbor does not wait for the payment any more");
    w.minutes(11)?;
    w.has_to_prove_again(&who, &let_go_despite(&payment)).await?;
    ensure!(w.went_past_unread(&payment).await? == 0, "nobody went past the notice, and Activity says so");
    let who = w.sign_in().await?;
    w.press(&who, &let_go_despite(&payment)).await?.done()?;
    ensure!(w.went_past_unread(&payment).await? == 1, "Activity does not say once who went past the notice");

    allows(&w, &who, &payment).await?;
    w.nights_without_word(2).await?;
    ensure!(taken(&w).await? == PRICE, "Harbor charged by itself while a notice waits that it can't read");
    charge_stops_once(&w, LOCKER, &payment).await?;
    ensure!(taken(&w).await? == PRICE + LOCKER, "the locker was to be taken once, and {} was taken in all", taken(&w).await?);
    w.deliver().await?;
    w.days(2).await?;
    w.proven().await
}

/// Staff charge the card on file. The first press asks them to look at the provider, and the second goes past the notice.
async fn charge_stops_once(w: &World, amount: i64, payment: &str) -> Result<()> {
    let what = json!({ "account_id": w.account(0), "amount_minor": amount, "how": "stored" });
    let (who, passed) = (w.sign_in().await?, w.went_past_unread(payment).await?);
    asks_to_look(&w.press(&who, &Press::new("/v1/payments".into(), what.clone())).await?)?;
    w.press(&who, &despite(what, "/v1/payments")).await?.done()?;
    ensure!(w.went_past_unread(payment).await? == passed + 1, "somebody charged past the notice, and Activity does not say so");
    Ok(())
}

/// Every way in which staff ask for money, by somebody who says that they have looked. All are refused, and nothing is asked for.
async fn nobody_takes_it_again(w: &mut World, reader: &str, amount: i64) -> Result<()> {
    let (before, pages) = (taken(w).await?, w.book().await?.pages.len());
    let (who, account) = (w.sign_in().await?, w.account(0).to_string());
    let charge = json!({ "account_id": account, "amount_minor": amount, "how": "stored" });
    stands(&w.press(&who, &despite(charge, "/v1/payments")).await?)?;
    w.at_reader(DESK, vec![AtReader::Pays { shopper: shopper(0) }]).await?;
    let at_reader = json!({ "account_id": account, "amount_minor": amount, "invoice_id": null });
    stands(&w.press(&who, &despite(at_reader, &format!("/v1/terminals/{reader}/payments"))).await?)?;
    stands(&w.press(&who, &despite(json!({ "kind": "card" }), &format!("/v1/billing/accounts/{account}/pay-link"))).await?)?;
    ensure!(taken(w).await? == before, "{} was taken although a notice waits that names a payment", taken(w).await? - before);
    ensure!(w.book().await?.pages.len() == pages, "there is a page to pay on although a notice waits that names a payment");
    Ok(())
}

/// Two payments were let go of. The notice that waits is about the older one, which the provider took. No way of asking for money may overlook
/// that, and once the key is right the payment is paid, and only what is still owed is taken.
#[tokio::test]
async fn the_older_of_two_that_were_let_go_was_the_one_that_was_paid() -> Result<()> {
    let Some(mut w) = club().await? else { return Ok(()) };
    let reader = w.add_reader(DESK).await?;
    let mut both = Vec::new();
    for (amount, arrives) in [(LOCKER, true), (TOWELS, false)] {
        let payment = hangs(&mut w, amount, arrives).await?;
        let who = w.sign_in().await?;
        w.press(&who, &Press::let_go(&payment)).await?.done()?;
        both.push(payment);
    }
    w.enters_notice_key(false).await?;
    w.deliver().await?;
    ensure!(w.unread()? > 0, "no notice waits unread, so this story shows nothing");
    nobody_takes_it_again(&mut w, &reader, LOCKER).await?;
    let who = w.sign_in().await?;
    for payment in &both {
        allows(&w, &who, payment).await?;
    }
    w.nights_without_word(2).await?;
    ensure!(taken(&w).await? == PRICE + LOCKER, "Harbor charged by itself while a notice waits that names a payment");

    the_key_is_right_and_another_pays(&mut w).await?;
    let now = w.get(&format!("/v1/payments/{}", both[0])).await?;
    ensure!(now["state"] == "paid", "the notice was read, and the payment is not paid: {now}");
    w.days(1).await?;
    if taken(&w).await? == PRICE + LOCKER {
        w.charge(0, TOWELS, None).await?.done()?;
    }
    ensure!(taken(&w).await? == PRICE + LOCKER + TOWELS, "each was to be taken once, and {} was taken in all", taken(&w).await?);
    w.deliver().await?;
    w.days(2).await?;
    w.proven().await
}

/// A link to pay was out before somebody let go of a payment that was taken. Whoever opens it then gets no page to pay on, and no reason
/// that is the club's own affair.
#[tokio::test]
async fn a_link_from_before_gives_no_page_while_a_notice_names_a_payment() -> Result<()> {
    let Some(mut w) = club().await? else { return Ok(()) };
    w.rents_a_locker(0, TOWELS).await?;
    let link = w.link_to_pay(0, "card", OPEN).await?;
    let payment = hangs(&mut w, LOCKER, true).await?;
    let who = w.sign_in().await?;
    w.press(&who, &Press::let_go(&payment)).await?.done()?;
    w.enters_notice_key(false).await?;
    w.deliver().await?;
    ensure!(w.unread()? > 0, "no notice waits unread, so this story shows nothing");

    let said = w.payer_sends("open", json!({ "secret": link })).await?;
    w.quiet().await?;
    ensure!(w.book().await?.pages.is_empty(), "a link from before opened a page to pay on although a notice waits that names a payment");
    ensure!(said.status == 409, "the payer was to be told to see the club: {} {}", said.status, said.body);
    let why = said.body["detail"].as_str().unwrap_or_default();
    ensure!(!why.is_empty() && !why.contains("notice") && !why.contains("key"), "the payer reads what only the club should: {why}");

    the_key_is_right_and_another_pays(&mut w).await?;
    ensure!(w.get(&format!("/v1/payments/{payment}")).await?["state"] == "paid", "the notice was read, and the payment is not paid");
    w.days(2).await?;
    w.proven().await
}

/// In a small club nobody pays for days. The right key alone has to be enough for what waits to be read.
#[tokio::test]
async fn the_right_key_is_enough_to_read_what_waits() -> Result<()> {
    let Some(mut w) = club().await? else { return Ok(()) };
    let payment = hangs(&mut w, LOCKER, true).await?;
    let who = w.sign_in().await?;
    w.press(&who, &Press::let_go(&payment)).await?.done()?;
    w.enters_notice_key(false).await?;
    w.deliver().await?;
    ensure!(w.unread()? > 0, "no notice waits unread, so this story shows nothing");
    w.enters_notice_key(true).await?;
    for _ in 0..3 {
        w.an_hour_goes_by().await?;
    }
    w.days(1).await?;
    ensure!(w.unread()? == 0, "the right key was entered a day ago, and {} notices still wait unread", w.unread()?);
    ensure!(w.get(&format!("/v1/payments/{payment}")).await?["state"] == "paid", "the notice was read, and the payment is not paid");
    w.proven().await
}

/// A notice that names no payment came after somebody let go. The link from before does not open, and one that a person makes after they
/// looked at the provider does.
#[tokio::test]
async fn a_link_made_after_somebody_looked_opens() -> Result<()> {
    let Some(mut w) = club().await? else { return Ok(()) };
    w.rents_a_locker(0, TOWELS).await?;
    let old = w.link_to_pay(0, "card", OPEN).await?;
    let payment = hangs(&mut w, LOCKER, false).await?;
    let who = w.sign_in().await?;
    w.press(&who, &Press::let_go(&payment)).await?.done()?;
    w.a_stranger_sends_a_notice().await?;
    let said = w.payer_sends("open", json!({ "secret": old })).await?;
    w.quiet().await?;
    ensure!(said.status == 409 && w.book().await?.pages.is_empty(), "the link from before was answered {}: {}", said.status, said.body);

    let path = format!("/v1/billing/accounts/{}/pay-link", w.account(0));
    let who = w.sign_in().await?;
    asks_to_look(&w.press(&who, &Press::new(path.clone(), json!({ "kind": "card" }))).await?)?;
    let made = w.press(&who, &despite(json!({ "kind": "card" }), &path)).await?.done()?;
    ensure!(w.went_past_unread(&payment).await? == 1, "Activity does not say once who went past the notice");
    let secret = made["url"].as_str().and_then(|u| u.split_once('#')).context("the link has no secret")?.1.to_string();
    let page = w.page_behind(&secret).await?;
    ensure!(w.on_page(&page, OnPage::Pays).await?, "nobody could pay on the page");
    w.deliver().await?;
    w.comes_back(&secret).await?;
    ensure!(taken(&w).await? == PRICE + TOWELS + LOCKER, "all that was owed was to be paid once, and {} was taken in all", taken(&w).await?);
    w.days(2).await?;
    w.proven().await
}

/// The provider took the money for a locker, and its answer was lost. Its notice came while the key for notices was wrong, so it
/// waits unread. Somebody looks in the wrong place and wants to let go of the payment. They are told what waits and what to do
/// about it. Once the key is right, the notice is read and the payment is paid.
#[tokio::test]
async fn nobody_lets_go_of_a_payment_while_its_notice_waits_unread() -> Result<()> {
    let Some(mut w) = club().await? else { return Ok(()) };
    let cloud = w.cloud().context("the functions were not started")?;
    let locker = w.rents_a_locker(0, LOCKER).await?;
    w.goes_silent(0, true).await?;
    let charge = w.charge(0, LOCKER, Some(&locker)).await?.done()?;
    let charge = charge["id"].as_str().context("the charge has no number")?.to_string();
    w.until_asked_to_the_end(&charge).await?;
    ensure!(taken(&w).await? == PRICE + LOCKER && w.is_open(&charge).await?, "the money was not taken in silence, so this story shows nothing");

    cloud.notices_need("0000000000000000000000000000000000000000000000000000000000000000");
    w.power_cut().await?;
    w.start().await?;
    w.deliver().await?;
    w.nights_without_word(1).await?;
    // Whoever asked the provider in that night has its answer by now.
    w.minutes(6)?;
    let unread = || cloud.files("notices/unread/").len();
    ensure!(unread() > 0 && w.is_open(&charge).await?, "no notice waits unread for this payment, so this story shows nothing");
    let who = w.sign_in().await?;
    let said = w.press(&who, &Press::let_go(&charge)).await?;
    ensure!(said.status == 409, "the notice of this payment waits unread, and somebody let go of it: {} {}", said.status, said.body);
    let why = said.body["detail"].as_str().unwrap_or_default();
    ensure!(why.contains("notice") && why.contains("key"), "nobody is told that a notice waits and what to do about it: {why}");
    ensure!(w.is_open(&charge).await?, "it was refused, and Harbor does not wait for the payment any more");

    cloud.notices_need(NOTICE_KEY);
    w.power_cut().await?;
    w.start().await?;
    for _ in 0..3 {
        w.an_hour_goes_by().await?;
    }
    ensure!(unread() == 0, "the key is right, and {} notices still wait unread", unread());
    ensure!(!w.is_open(&charge).await?, "the notice was read, and the payment still has no end");
    w.speaks(0).await?;
    w.days(2).await?;
    ensure!(taken(&w).await? == PRICE + LOCKER, "the month and the locker were to be taken once, and {} came in", taken(&w).await?);
    w.proven().await
}
