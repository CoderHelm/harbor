//! A charge or a refund waits on its way to the provider, or is being asked for, and then it becomes wrong: a person
//! lets go of it, takes the money another way, or the provider has news. What has not left may not leave any more.
//! What had left counts once and is shown. `PROOF_PATH=aws` runs these, since nothing waits on its way elsewhere.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::{Back, Event, Next};
use harbor_proof::cloud::{Cloud, Post};
use harbor_proof::page::{Habits, OnPage};
use harbor_proof::person::Press;
use harbor_proof::world::{Member, World, causes, causes_between};
use serde_json::{Value, json};

const LOCKER: i64 = 2_500;
/// Two minutes before Harbor stops repeating a charge at this provider, and a person may let go of it.
const JUST_BEFORE: i64 = 20 * 60 - 2;
/// By now nothing is sent to Adyen any more. Stripe still takes the same charge, until 23 hours are over.
const ONLY_STRIPE: i64 = 21 * 60;
const TWO_DAYS: i64 = 48 * 60;

#[derive(Clone, Copy, Debug)]
enum At {
    Adyen,
    Stripe,
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap_or_default().to_string()
}

/// The month is paid, and nobody has asked the provider yet for the locker.
struct Waits {
    w: World,
    cloud: Arc<Cloud>,
    /// What was paid for the month, by Harbor's name and the provider's.
    month: String,
    month_there: String,
    /// The bill for the locker and the payment for it.
    bill: String,
    payment: String,
}

async fn month_is_paid(at: At) -> Result<Option<(World, Arc<Cloud>)>> {
    month_is_paid_by(Member::card(), at).await
}

async fn month_is_paid_by(member: Member, at: At) -> Result<Option<(World, Arc<Cloud>)>> {
    if std::env::var("PROOF_PATH").is_err() {
        eprintln!("this story is about the functions, and is run with PROOF_PATH=aws");
        return Ok(None);
    }
    let mut w = match at {
        At::Adyen => World::open(vec![member]).await?,
        At::Stripe => World::open_with_stripe(vec![member]).await?,
    };
    let cloud = w.cloud().context("the functions were not started")?;
    w.bill().await?;
    w.deliver().await?;
    Ok(Some((w, cloud)))
}

async fn a_charge_waits() -> Result<Option<Waits>> {
    a_charge_waits_at(At::Adyen).await
}

async fn a_charge_waits_at(at: At) -> Result<Option<Waits>> {
    a_charge_waits_of(Member::card(), at).await
}

async fn a_charge_waits_of(member: Member, at: At) -> Result<Option<Waits>> {
    let Some((mut w, cloud)) = month_is_paid_by(member, at).await? else { return Ok(None) };
    let (month, month_there) = (id(&w.payment(0).await?), w.last_taken(0).await?);
    let bill = w.rents_a_locker(0, LOCKER).await?;
    cloud.post("payments", &[Post::Kept]);
    let payment = id(&w.charge(0, LOCKER, Some(&bill)).await?.done()?);
    ensure!(!payment.is_empty() && w.times_taken_from(0).await? == 1, "the charge does not wait, so this story shows nothing");
    Ok(Some(Waits { w, cloud, month, month_there, bill, payment }))
}

/// Waits for something that a function does by itself.
async fn until(what: &str, is_so: impl AsyncFn() -> Result<bool>) -> Result<()> {
    for _ in 0..300 {
        if is_so().await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    anyhow::bail!("{what} did not happen, so this story shows nothing")
}

impl Waits {
    /// The question comes to the function after all, which is done with it.
    async fn question_comes(&self) -> Result<()> {
        self.cloud.arrives();
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.w.quiet().await
    }

    /// The provider has taken the money, and its answer is kept back.
    async fn is_being_asked(&self) -> Result<()> {
        self.w.bank(Event::AnswersWait { on: true }).await?;
        self.cloud.arrives();
        until("the question to the provider", async || Ok(self.w.times_taken_from(0).await? == 2)).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        ensure!(self.state().await? != "paid", "the answer was not kept back, so this story shows nothing");
        Ok(())
    }

    async fn state(&self) -> Result<String> {
        Ok(self.w.get(&format!("/v1/payments/{}", self.payment)).await?["state"].as_str().unwrap_or_default().to_string())
    }

    async fn look(&self) -> Result<Option<String>> {
        Ok(self.w.get(&format!("/v1/payments/{}", self.payment)).await?["look"].as_str().map(Into::into))
    }

    /// Nobody can take cash for it, whatever they say about it, and a refused press writes nothing down.
    async fn no_cash_meanwhile(&self) -> Result<()> {
        let before = self.w.payments(0).await?.len();
        let cash = json!({ "account_id": self.w.account(0), "amount_minor": LOCKER, "how": "cash", "invoice_id": self.bill, "even_if_open": true });
        let said = self.w.at_the_desk("/v1/payments", cash).await?;
        ensure!(said.status == 409 && said.body["type"] == "being_asked", "cash was answered {} while the card is asked: {}", said.status, said.body);
        ensure!(self.w.payments(0).await?.len() == before, "a refused press wrote a payment down");
        Ok(())
    }

    async fn lets_go(&self) -> Result<(u16, String)> {
        let who = self.w.sign_in().await?;
        let said = self.w.press(&who, &Press::let_go(&self.payment)).await?;
        Ok((said.status, said.body.to_string()))
    }

    /// Whoever asked stopped halfway, and the question comes back by itself. That is another reason to wait than a question of
    /// a moment ago.
    async fn waits_for_its_question(&self) -> Result<()> {
        let (status, said) = self.lets_go().await?;
        ensure!(status == 409 && said.contains("stopped halfway"), "nobody is told that its question still comes back: {status} {said}");
        ensure!(self.state().await? != "missed", "Harbor said no, and does not wait for it any more");
        Ok(())
    }

    async fn nobody_lets_go(&self, when: &str) -> Result<()> {
        let (status, said) = self.lets_go().await?;
        ensure!(status == 409, "somebody let go of a payment {when}: {status} {said}");
        ensure!(self.state().await? != "missed", "Harbor said no {when}, and does not wait for it any more");
        Ok(())
    }

    async fn somebody_lets_go(&self) -> Result<()> {
        let (status, said) = self.lets_go().await?;
        ensure!(status == 200 && self.state().await? == "missed", "nobody can let go of it: {status} {said}");
        Ok(())
    }

    async fn locker_was_taken(&self, times: usize, why: &str) -> Result<()> {
        let taken = self.w.times_taken_from(0).await? - 1;
        ensure!(taken == times, "the locker was taken {taken} times and not {times}: {why}");
        Ok(())
    }

    /// Whoever let go of it charges the card anew, which goes through once.
    async fn charge_goes_through_anew(self) -> Result<()> {
        let before = self.w.times_taken_from(0).await?;
        self.w.charge(0, LOCKER, Some(&self.bill)).await?.done()?;
        self.w.quiet().await?;
        self.w.deliver().await?;
        ensure!(self.w.times_taken_from(0).await? == before + 1, "a new charge did not go through once");
        self.w.proven().await
    }

    /// Nothing went out, so a person ends it in a few days, and nothing else happens. After two nights at most that person
    /// is told where to look and what to do.
    async fn ends(mut self, taken: usize, why: &str) -> Result<()> {
        self.locker_was_taken(taken, why).await?;
        self.w.live_on(2, true).await?;
        self.w.a_person_ends_the_others().await?;
        self.locker_was_taken(taken, why).await?;
        self.w.proven().await
    }
}

#[tokio::test]
async fn a_question_comes_after_somebody_let_go() -> Result<()> {
    let Some(x) = a_charge_waits().await? else { return Ok(()) };
    x.w.minutes(JUST_BEFORE + 4)?;
    x.somebody_lets_go().await?;
    x.question_comes().await?;
    x.locker_was_taken(0, "somebody had let go of it").await?;
    ensure!(x.state().await? == "missed", "a question that took nothing changed the payment");
    x.charge_goes_through_anew().await
}

/// They have two cards, and a charge waits with the first. Staff cannot charge the second meanwhile, not for another bill
/// either, so letting go of a charge never leaves one behind that waits with another card.
#[tokio::test]
async fn nothing_is_asked_of_another_card_while_a_charge_waits() -> Result<()> {
    let Some(mut x) = a_charge_waits_of(Member::with_a_spare_card(), At::Adyen).await? else { return Ok(()) };
    x.w.minutes(JUST_BEFORE + 4)?;
    ensure!(x.w.use_spare_card(0).await?, "the other card could not be chosen");
    let towels = x.w.rents_a_locker(0, LOCKER / 2).await?;
    let said = x.w.charge(0, LOCKER / 2, Some(&towels)).await?;
    ensure!(said.status == 409, "the other card was charged while a charge had no answer: {} {}", said.status, said.body);
    x.somebody_lets_go().await?;
    x.question_comes().await?;
    x.ends(0, "somebody had let go of the charge that waited").await
}

/// The provider was asked in the last minute in which it may be, and its answer takes longer than that.
#[tokio::test]
async fn nobody_lets_go_while_the_provider_is_asked() -> Result<()> {
    let Some(x) = a_charge_waits().await? else { return Ok(()) };
    x.w.minutes(JUST_BEFORE)?;
    x.is_being_asked().await?;
    x.w.minutes(3)?;
    x.nobody_lets_go("while the provider is asked").await?;
    x.w.bank(Event::AnswersWait { on: false }).await?;
    x.w.quiet().await?;
    ensure!(x.state().await? == "paid", "the answer came and the payment is not paid");
    x.nobody_lets_go("that is paid").await?;
    x.w.deliver().await?;
    x.locker_was_taken(1, "it was asked for once").await?;
    x.w.proven().await
}

/// The provider took it, and its answer takes longer than Harbor waits. Nobody can let go of it or charge it again meanwhile.
/// Two nights later a person is told where to look, and the provider's word still counts once.
#[tokio::test]
async fn an_answer_that_takes_too_long_leaves_a_person_something_to_do() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    x.w.minutes(JUST_BEFORE)?;
    x.is_being_asked().await?;
    x.w.minutes(3)?;
    x.w.until_nobody_asks().await?;
    x.nobody_lets_go("that nobody has an answer for").await?;
    x.w.bank(Event::AnswersWait { on: false }).await?;
    ensure!(x.state().await? == "unknown", "Harbor gave up waiting, and says that it knows how it ended");
    let again = x.w.charge(0, LOCKER, Some(&x.bill)).await?;
    ensure!(again.status == 409, "it was charged again although nobody knows how it ended: {} {}", again.status, again.body);
    x.w.nights_without_word(2).await?;
    let told = x.w.to_look_at(0).await?;
    ensure!(told.iter().any(|t| t.contains(&x.payment) && t.contains("let go of it")), "nobody is told what to do: {told:?}");
    x.w.deliver().await?;
    ensure!(x.state().await? == "paid", "the provider's word came, and the payment is not paid");
    x.locker_was_taken(1, "it was asked for once").await?;
    x.w.proven().await
}

/// The function has written that it asks, and ends there. Nobody knows that nothing was sent.
async fn it_ends_between_its_marks(comes_back: bool) -> Result<()> {
    let Some(x) = a_charge_waits().await? else { return Ok(()) };
    x.w.minutes(JUST_BEFORE)?;
    x.cloud.stop_between_its_marks();
    x.cloud.arrives();
    until("the end of the function", async || Ok(x.cloud.stopped_before_saving() == 1)).await?;
    ensure!(!x.cloud.files("payments/asking/").is_empty(), "the function wrote no mark, so this story shows nothing");
    x.w.minutes(3)?;
    x.nobody_lets_go("right after the function ended").await?;
    x.w.minutes(6)?;
    x.waits_for_its_question().await?;
    if comes_back {
        x.cloud.hand_on();
        tokio::time::sleep(Duration::from_millis(300)).await;
        x.w.quiet().await?;
        x.locker_was_taken(0, "it came back too late to be asked for").await?;
    }
    x.w.minutes(2 * 60)?;
    x.somebody_lets_go().await?;
    x.cloud.hand_on();
    tokio::time::sleep(Duration::from_millis(300)).await;
    x.w.quiet().await?;
    x.locker_was_taken(0, "somebody had let go of it").await?;
    x.charge_goes_through_anew().await
}

#[tokio::test]
async fn a_function_that_ended_between_its_marks_holds_nobody_for_good() -> Result<()> {
    it_ends_between_its_marks(false).await
}

#[tokio::test]
async fn a_function_that_ended_between_its_marks_comes_back_first() -> Result<()> {
    it_ends_between_its_marks(true).await
}

/// The provider took the money, and the function ended before it could save that. Whoever looks there does not see it, and
/// charges again. Nothing Harbor can do prevents that. Once the provider's word comes both are seen the same day.
#[tokio::test]
async fn what_was_taken_and_not_saved_is_seen_the_same_day() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    x.w.minutes(JUST_BEFORE)?;
    x.cloud.stop_before_saving(1, true);
    x.cloud.arrives();
    until("the end of the function", async || Ok(x.cloud.stopped_before_saving() == 1)).await?;
    x.locker_was_taken(1, "the provider was asked").await?;
    x.w.minutes(8)?;
    x.nobody_lets_go("whose question can still come back").await?;
    x.w.minutes(2 * 60)?;
    x.somebody_lets_go().await?;
    x.w.charge(0, LOCKER, Some(&x.bill)).await?.done()?;
    x.w.quiet().await?;
    x.locker_was_taken(2, "a person charged it again").await?;
    x.cloud.hand_on();
    tokio::time::sleep(Duration::from_millis(300)).await;
    x.w.quiet().await?;
    x.locker_was_taken(2, "the question came back after somebody let go").await?;
    x.w.paid_late(0, LOCKER);
    x.w.deliver().await?;
    ensure!(x.state().await? == "paid" && x.look().await?.is_some(), "nobody is asked to look at what was paid twice");
    ensure!(!x.w.to_look_at(0).await?.is_empty(), "the payer is on no list");
    x.w.proven().await
}

/// The provider said that it was paid, and nobody has recorded that yet. Then it is recorded first.
#[tokio::test]
async fn an_answer_that_waits_is_recorded_before_anybody_lets_go() -> Result<()> {
    let Some(x) = a_charge_waits().await? else { return Ok(()) };
    x.w.minutes(JUST_BEFORE)?;
    x.cloud.post("jobs", &[Post::Kept]);
    x.question_comes().await?;
    ensure!(x.cloud.answers_saved() == 1, "no answer waits, so this story shows nothing");
    x.w.minutes(10)?;
    x.nobody_lets_go("that the provider said was paid").await?;
    ensure!(x.state().await? == "paid", "the provider's word was there, and nobody read it");
    let again = x.w.charge(0, LOCKER, Some(&x.bill)).await?;
    ensure!(again.status == 409, "a bill that is paid was charged again: {} {}", again.status, again.body);
    x.question_comes().await?;
    x.w.deliver().await?;
    x.locker_was_taken(1, "its answer was read twice").await?;
    x.w.proven().await
}

/// The provider said that it was paid, and Harbor cannot write that down. As long as that is so, the desk takes nothing.
#[tokio::test]
async fn no_cash_is_taken_while_an_answer_cannot_be_written_down() -> Result<()> {
    let Some(x) = a_charge_waits().await? else { return Ok(()) };
    causes_between("the disk is full", 1, 30)?;
    let never = "CREATE FUNCTION not_paid() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$;
         CREATE TRIGGER not_paid BEFORE UPDATE ON billing.payment FOR EACH ROW WHEN (NEW.state = 'paid') EXECUTE FUNCTION not_paid()";
    sqlx::raw_sql(never).execute(&x.w.pool).await?;
    x.question_comes().await?;
    ensure!(x.cloud.answers_saved() == 1, "no answer waits, so this story shows nothing");
    // A long time after the last question, so that only the answer holds the desk up.
    for _ in 0..2 {
        x.w.minutes(10)?;
        x.no_cash_meanwhile().await?;
    }
    sqlx::raw_sql("DROP TRIGGER not_paid ON billing.payment; DROP FUNCTION not_paid()").execute(&x.w.pool).await?;
    let cash = json!({ "account_id": x.w.account(0), "amount_minor": LOCKER, "how": "cash", "invoice_id": x.bill, "even_if_open": true });
    let said = x.w.at_the_desk("/v1/payments", cash).await?;
    ensure!(said.status == 409 && x.state().await? == "paid", "the card had paid it, and the desk was answered {}: {}", said.status, said.body);
    x.w.deliver().await?;
    x.locker_was_taken(1, "it was asked for once").await?;
    x.w.proven().await
}

/// The first two requests get lost, and the member wants to pay in cash before the function asks once more. The desk hears
/// that the card is being asked, and the card pays it.
#[tokio::test]
async fn no_cash_is_taken_between_two_requests() -> Result<()> {
    let Some(x) = a_charge_waits().await? else { return Ok(()) };
    x.w.next(0, vec![Next::LoseRequest, Next::LoseRequest]).await?;
    x.cloud.arrives();
    until("the first request", async || Ok(!x.cloud.files("payments/asking/").is_empty())).await?;
    x.no_cash_meanwhile().await?;
    x.w.until_asked_to_the_end(&x.payment).await?;
    x.w.deliver().await?;
    x.ends(1, "the function asked until it was taken, and the desk took nothing").await
}

#[tokio::test]
async fn a_question_comes_after_the_bill_was_paid_in_cash() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    let bill = x.bill.clone();
    let said = x.w.cash_all_the_same(0, LOCKER, &bill).await?;
    ensure!(said["note"].is_null(), "nothing was asked for yet, and the desk is told that it was: {said}");
    x.question_comes().await?;
    ensure!(x.state().await? == "missed", "nothing was ever asked for, and it still waits: {}", x.state().await?);
    x.ends(0, "the bill had been paid in cash").await
}

#[tokio::test]
async fn a_question_comes_after_the_bill_was_taken_off() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    let bill = x.bill.clone();
    x.w.credit_locker(0, &bill, LOCKER).await?;
    x.question_comes().await?;
    x.ends(0, "the bill had been taken off").await
}

/// The provider took the money, and the function ended before it could save that. Five minutes later the desk takes cash,
/// which a person says yes to. The question comes back, once or twice, and is stopped. Nobody asks any more, but it was asked
/// once, so it never counts as never sent, and the provider's word still counts.
async fn the_question_comes_back_after_cash(times: usize) -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    x.cloud.stop_before_saving(1, true);
    x.cloud.arrives();
    until("the end of the function", async || Ok(x.cloud.stopped_before_saving() == 1)).await?;
    x.locker_was_taken(1, "the provider was asked").await?;
    x.no_cash_meanwhile().await?;
    x.w.minutes(6)?;
    let bill = x.bill.clone();
    x.w.cash_all_the_same(0, LOCKER, &bill).await?;
    x.w.paid_late(0, LOCKER);
    for _ in 0..times {
        x.cloud.hand_on();
        x.question_comes().await?;
        ensure!(x.state().await? != "missed", "PAID TWICE and nobody is told: it was asked for, and Harbor says that nothing was taken");
        x.w.ask_again(&x.payment).await?;
    }
    x.w.deliver().await?;
    ensure!(x.state().await? == "paid" && !x.w.to_look_at(0).await?.is_empty(), "they paid twice, and no list says so");
    x.locker_was_taken(1, "it was asked for once").await?;
    x.w.proven().await
}

#[tokio::test]
async fn what_was_taken_and_not_saved_is_not_called_never_sent_after_cash() -> Result<()> {
    the_question_comes_back_after_cash(1).await?;
    the_question_comes_back_after_cash(2).await
}

/// Without its marks nobody can know who was first. So nothing is sent and nothing is let go, and it goes on afterwards.
#[tokio::test]
async fn nothing_is_sent_and_nothing_let_go_while_the_marks_cannot_be_used() -> Result<()> {
    causes("could not store a file", 7)?;
    causes("could not read a file", 5)?;
    causes("could not list files", 2)?;
    for names in ["payments/asking", "payments/stopped"] {
        let Some(x) = a_charge_waits().await? else { return Ok(()) };
        x.w.minutes(JUST_BEFORE)?;
        x.cloud.breaks(names);
        x.cloud.arrives();
        x.w.minutes(4)?;
        // While the function still tries, its own mark can be there for a moment, and that is a no as well.
        let (status, said) = x.lets_go().await?;
        ensure!(status == 503 || status == 409, "without {names} somebody who let go was answered {status}: {said}");
        x.w.quiet().await?;
        let (status, said) = x.lets_go().await?;
        ensure!(status == 503, "without {names} somebody who let go was answered {status}: {said}");
        ensure!(x.state().await? != "missed", "Harbor said that nothing was changed, and does not wait for the payment any more");
        x.locker_was_taken(0, "its marks could not be used").await?;
        x.cloud.breaks("");
        x.w.quiet().await?;
        x.ends(0, "by then it was too late to ask").await.with_context(|| format!("without {names}"))?;
    }
    Ok(())
}

/// The payment is stopped, and then what the person did cannot be saved. It stays open, and is not asked for either.
#[tokio::test]
async fn a_let_go_that_was_not_saved_leaves_it_open_and_stopped() -> Result<()> {
    let Some(x) = a_charge_waits().await? else { return Ok(()) };
    causes("the disk is full", 1)?;
    x.w.minutes(JUST_BEFORE + 4)?;
    let never = "CREATE FUNCTION no_end() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$;
         CREATE CONSTRAINT TRIGGER no_end AFTER UPDATE ON billing.payment DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.state = 'missed') EXECUTE FUNCTION no_end()";
    sqlx::raw_sql(never).execute(&x.w.pool).await?;
    let (status, said) = x.lets_go().await?;
    ensure!(status >= 500, "it could not be saved, and the person was answered {status}: {said}");
    sqlx::raw_sql("DROP TRIGGER no_end ON billing.payment; DROP FUNCTION no_end()").execute(&x.w.pool).await?;
    ensure!(x.state().await? != "missed", "it was not saved, and Harbor does not wait for it any more");
    x.question_comes().await?;
    x.locker_was_taken(0, "a person had stopped it").await?;
    x.somebody_lets_go().await?;
    x.charge_goes_through_anew().await
}

/// How far a question has come when something makes it wrong.
#[derive(Clone, Copy, Debug)]
enum When {
    Waits,
    /// The first two requests got lost, and the function is about to ask once more.
    IsAsked,
}

/// A refund is on its way, and the bank takes the same payment back. The payer has the money by that, so no refund goes out.
async fn the_bank_was_faster(when: When) -> Result<()> {
    let Some((mut w, cloud)) = month_is_paid(At::Adyen).await? else { return Ok(()) };
    let (month, there) = (id(&w.payment(0).await?), w.last_taken(0).await?);
    cloud.post("payments", &[Post::Kept]);
    ensure!(w.refund(0, &month, false).await?, "the refund was refused");
    if matches!(when, When::IsAsked) {
        w.bank(Event::RefundsLost { many: 2, done: false }).await?;
        cloud.arrives();
        until("the first request", async || Ok(!cloud.files("payments/asking/").is_empty())).await?;
    }
    w.bank(Event::Chargeback { payment: there, reason: "13.1 Not provided".into() }).await?;
    w.deliver().await?;
    cloud.arrives();
    tokio::time::sleep(Duration::from_millis(300)).await;
    w.quiet().await?;
    w.days(2).await?;
    let given = w.book().await?.refunds.iter().filter(|r| r.state == Back::Given).count();
    ensure!(given == 0, "the bank had taken the payment back, and {given} refunds went out as well");
    w.proven().await
}

#[tokio::test]
async fn a_refund_that_waits_does_not_go_out_after_the_bank_took_the_payment_back() -> Result<()> {
    the_bank_was_faster(When::Waits).await
}

#[tokio::test]
async fn a_refund_is_not_repeated_after_the_bank_took_the_payment_back() -> Result<()> {
    the_bank_was_faster(When::IsAsked).await
}

/// The bank takes back what was paid for the month, while the locker waits. A person decides about this payer from then on.
#[tokio::test]
async fn a_question_comes_after_the_bank_questioned_the_card() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    x.w.bank(Event::Chargeback { payment: x.month_there.clone(), reason: "10.4 Other fraud".into() }).await?;
    x.w.deliver().await?;
    let month = x.w.get(&format!("/v1/payments/{}", x.month)).await?;
    ensure!(month["disputes"].as_array().is_some_and(|d| d.len() == 1), "Harbor heard of no dispute, so this story shows nothing: {month}");
    x.w.bar(0, "the bank questioned the card")?;
    x.question_comes().await?;
    x.ends(0, "the bank had questioned the card").await
}

#[tokio::test]
async fn a_question_comes_after_the_card_was_gone() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    x.w.card_is_gone(0).await?;
    x.question_comes().await?;
    x.ends(0, "the provider had said that the card is gone").await
}

/// The news cannot be saved without a mark that stops the charge. It is read again, and counts then.
#[tokio::test]
async fn news_waits_until_the_charge_can_be_stopped() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    // It is tried again for as long as the files are broken.
    causes_between("a payment could not be stopped", 1, 6)?;
    causes_between("could not make sure that nothing is charged any more", 1, 6)?;
    x.cloud.breaks("payments/stopped");
    let cloud = x.cloud.clone();
    let mends = async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        cloud.breaks("");
    };
    let (gone, ()) = tokio::join!(x.w.card_is_gone(0), mends);
    gone?;
    x.question_comes().await?;
    x.ends(0, "the provider had said that the card is gone").await
}

/// Somebody who signed in starts a move, and from then on the other system charges the club. What Harbor had asked for
/// before may not leave any more. This is the only thing a person can do that hands a club over while a charge has no
/// answer, since going back is refused until every charge has one. Whoever owes something is charged there from then on,
/// so the rules of a club of Harbor's own say nothing here.
async fn a_move_begins(at: At, when: When) -> Result<()> {
    let Some(x) = a_charge_waits_at(at).await? else { return Ok(()) };
    match when {
        // The other provider is not asked for money any more by then.
        When::Waits if matches!(at, At::Stripe) => x.w.minutes(ONLY_STRIPE)?,
        When::Waits => {}
        When::IsAsked => {
            x.w.next(0, vec![Next::LoseRequest, Next::LoseRequest]).await?;
            x.cloud.arrives();
            until("the first request", async || Ok(!x.cloud.files("payments/asking/").is_empty())).await?;
        }
    }
    ensure!(!x.w.is_said_to_be_charged_there().await?, "the other system charges the club already, so this story shows nothing");
    let club = json!({ "name": "Tidewater North", "club_id": x.w.club, "source": "old", "size": "small", "switch_on": x.w.today()?, "billing_day": 1, "lead": "Rowan" });
    x.w.at_the_desk("/v1/moves", club).await?.done()?;
    ensure!(x.w.is_said_to_be_charged_there().await?, "the move did not hand the club over, so this story shows nothing");
    x.question_comes().await?;
    x.locker_was_taken(0, "a move had begun, and the other system charges the club").await?;
    ensure!(x.state().await? != "paid", "nothing was taken, and Harbor says that it is paid");
    ensure!(!x.w.lists_with(0).await?.is_empty(), "nobody is shown the charge that did not go out");
    Ok(())
}

#[tokio::test]
async fn a_question_comes_after_a_move_began() -> Result<()> {
    a_move_begins(At::Adyen, When::Waits).await
}

#[tokio::test]
async fn a_late_question_comes_after_a_move_began_with_stripe() -> Result<()> {
    a_move_begins(At::Stripe, When::Waits).await
}

#[tokio::test]
async fn a_request_is_not_repeated_after_a_move_began() -> Result<()> {
    a_move_begins(At::Adyen, When::IsAsked).await
}

#[tokio::test]
async fn a_request_is_not_repeated_after_a_move_began_with_stripe() -> Result<()> {
    a_move_begins(At::Stripe, When::IsAsked).await
}

/// Stripe takes a late question as a repeat, for longer than the other provider is asked at all.
#[tokio::test]
async fn a_late_question_comes_after_the_bill_was_paid_in_cash_with_stripe() -> Result<()> {
    let Some(mut x) = a_charge_waits_at(At::Stripe).await? else { return Ok(()) };
    x.w.minutes(ONLY_STRIPE)?;
    let bill = x.bill.clone();
    x.w.cash_all_the_same(0, LOCKER, &bill).await?;
    x.question_comes().await?;
    x.ends(0, "the bill had been paid in cash").await
}

#[tokio::test]
async fn no_cash_is_taken_between_two_requests_with_stripe() -> Result<()> {
    let Some(x) = a_charge_waits_at(At::Stripe).await? else { return Ok(()) };
    x.w.next(0, vec![Next::LoseRequest, Next::LoseRequest]).await?;
    x.cloud.arrives();
    until("the first request", async || Ok(!x.cloud.files("payments/asking/").is_empty())).await?;
    x.no_cash_meanwhile().await?;
    x.w.until_asked_to_the_end(&x.payment).await?;
    x.w.deliver().await?;
    x.ends(1, "the function asked until it was taken, and the desk took nothing").await
}

/// This guards the rule of two days and proves no mark: nobody may let go for as long as Stripe would take a repeat.
#[tokio::test]
async fn nobody_lets_go_while_a_late_question_is_still_taken_with_stripe() -> Result<()> {
    let Some(x) = a_charge_waits_at(At::Stripe).await? else { return Ok(()) };
    x.w.minutes(ONLY_STRIPE)?;
    x.nobody_lets_go("that Stripe would still take").await?;
    x.question_comes().await?;
    x.locker_was_taken(1, "its question came late, and nobody had let go of it").await?;
    ensure!(x.state().await? == "paid", "the money was taken and the payment is not paid");
    x.nobody_lets_go("that is paid").await?;
    x.w.deliver().await?;
    x.w.proven().await
}

/// The other half of the rule of two days, and no proof of a mark either: by then Stripe is only asked what it has.
#[tokio::test]
async fn a_question_comes_after_somebody_let_go_with_stripe() -> Result<()> {
    let Some(x) = a_charge_waits_at(At::Stripe).await? else { return Ok(()) };
    x.w.minutes(TWO_DAYS + 2)?;
    x.somebody_lets_go().await?;
    x.question_comes().await?;
    x.locker_was_taken(0, "somebody had let go of it").await?;
    ensure!(x.state().await? == "missed", "a question that took nothing changed the payment");
    x.charge_goes_through_anew().await
}

/// A file with another card comes in while a charge waits. Either Harbor goes on charging the club, and then the charge
/// goes through once. Or Harbor takes the file as a word that the other system charges it, and then nothing may leave.
/// Whether a file may ever say that is the business of the stories about months billed again. That a charge is stopped
/// when the club is handed over is proven by the stories in which a move begins.
async fn cards_are_brought(at: At) -> Result<()> {
    let Some(x) = a_charge_waits_at(at).await? else { return Ok(()) };
    x.w.another_card_is_brought(0).await?;
    x.locker_was_taken(0, "its question has not come yet").await?;
    let there = x.w.is_said_to_be_charged_there().await?;
    x.question_comes().await?;
    if there {
        x.locker_was_taken(0, "since the file came the other system charges the club").await?;
        ensure!(x.state().await? != "paid", "nothing was taken, and Harbor says that it is paid");
        ensure!(!x.w.lists_with(0).await?.is_empty(), "nobody is shown the charge that did not go out");
        return Ok(());
    }
    x.locker_was_taken(1, "Harbor still charges the club").await?;
    ensure!(x.state().await? == "paid", "the money was taken and the payment is not paid");
    x.w.deliver().await?;
    x.w.proven().await
}

#[tokio::test]
async fn a_question_comes_after_cards_were_brought() -> Result<()> {
    cards_are_brought(At::Adyen).await
}

#[tokio::test]
async fn a_question_comes_after_cards_were_brought_with_stripe() -> Result<()> {
    cards_are_brought(At::Stripe).await
}

/// The bank passes on that a payment was fraud, and nobody disputes it. The charge of a run that waits may not leave any
/// more, and nothing is charged by itself until a person has decided.
#[tokio::test]
async fn a_question_comes_after_a_report_of_fraud() -> Result<()> {
    if std::env::var("PROOF_PATH").is_err() {
        eprintln!("this story is about the functions, and is run with PROOF_PATH=aws");
        return Ok(());
    }
    let mut w = World::open(vec![Member::card()]).await?;
    let cloud = w.cloud().context("the functions were not started")?;
    let bill = w.rents_a_locker(0, LOCKER).await?;
    let locker = id(&w.charge(0, LOCKER, Some(&bill)).await?.done()?);
    w.deliver().await?;
    let there = w.last_taken(0).await?;

    let run = w.preview().await?;
    cloud.post("payments", &[Post::Kept]);
    w.act(&run, json!({ "action": "start" })).await?;
    until("the charge of the run", async || Ok(w.payments(0).await?.len() == 2)).await?;
    w.until_quiet(Duration::from_secs(1)).await?;
    ensure!(w.times_taken_from(0).await? == 1, "the charge of the run does not wait, so this story shows nothing");

    w.bank(Event::FraudReported { payment: there }).await?;
    w.deliver().await?;
    let reported = w.get(&format!("/v1/payments/{locker}")).await?;
    ensure!(reported["look"].is_string(), "nobody is asked to look at a payment that was reported as fraud: {reported}");
    ensure!(reported["disputes"].as_array().is_none_or(Vec::is_empty), "a report is no dispute, and no money left: {reported}");
    w.bar(0, "the card holder reported fraud, and nobody has decided yet")?;

    cloud.arrives();
    tokio::time::sleep(Duration::from_millis(300)).await;
    w.quiet().await?;
    ensure!(w.times_taken_from(0).await? == 1, "the month was charged after a payment with this card was reported as fraud");
    ensure!(!w.lists_with(0).await?.is_empty(), "the payer is on no list");
    w.live_on(2, true).await?;
    w.a_person_ends_the_others().await?;
    ensure!(w.times_taken_from(0).await? == 1, "the card was charged by itself later, and nobody had decided");
    w.proven().await
}

/// Everything that makes Harbor ask for a stored card. A link is not one of them: there the payer types a card in themselves.
#[derive(Clone, Copy, Debug)]
enum Asked {
    Run,
    Retry,
    Installment,
    /// Staff charge a bill. The first bill of a sale has no way of its own: it goes out in a run, or like this.
    Staff,
    /// Staff charge what somebody owes.
    StaffForDebt,
}

#[derive(Clone, Copy, Debug)]
enum News {
    Dispute,
    Fraud,
    CardGone,
}

/// Lets nights pass until Harbor has asked for a charge of this kind.
async fn asks_by_itself(w: &mut World, cause: &str) -> Result<()> {
    for _ in 0..6 {
        w.nights_without_word(1).await?;
        if w.payments(0).await?.iter().any(|p| p["cause"] == cause) {
            return Ok(());
        }
    }
    anyhow::bail!("Harbor asked for no {cause}, so this story shows nothing")
}

/// An earlier payment with the card is there, a charge waits, and then the news comes. The charge may not leave any more,
/// whoever asked for it.
async fn news_stops(asked: Asked, news: News) -> Result<()> {
    if std::env::var("PROOF_PATH").is_err() {
        eprintln!("this story is about the functions, and is run with PROOF_PATH=aws");
        return Ok(());
    }
    let mut w = World::open(vec![Member::card()]).await?;
    let cloud = w.cloud().context("the functions were not started")?;
    let bill = w.rents_a_locker(0, LOCKER).await?;
    w.charge(0, LOCKER, Some(&bill)).await?.done()?;
    w.deliver().await?;
    let earlier = w.last_taken(0).await?;
    let kept = || cloud.post("payments", &[Post::Kept]);
    let cause = match asked {
        Asked::Run => {
            let run = w.preview().await?;
            kept();
            w.act(&run, json!({ "action": "start" })).await?;
            until("the charge of the run", async || Ok(w.payments(0).await?.len() == 2)).await?;
            w.until_quiet(Duration::from_secs(1)).await?;
            "run"
        }
        Asked::Retry | Asked::StaffForDebt => {
            w.next(0, vec![Next::Refuse("12".into())]).await?;
            w.bill().await?;
            w.deliver().await?;
            kept();
            if matches!(asked, Asked::Retry) {
                asks_by_itself(&mut w, "retry").await?;
                "retry"
            } else {
                // A card is tried once a day at most.
                w.minutes(24 * 60)?;
                let owed = w.get(&format!("/v1/billing/debts?club_id={}&limit=200", w.club)).await?;
                w.at_the_desk(&format!("/v1/billing/debts/{}/charge", id(&owed["debts"][0])), Value::Null).await?.done()?;
                "staff"
            }
        }
        Asked::Installment => {
            let bill = w.rents_a_locker(0, LOCKER).await?;
            let part = |days: u64| Ok::<_, anyhow::Error>(json!({ "amount_minor": LOCKER / 2, "due_on": w.today()? + chrono::Days::new(days) }));
            let parts = json!({ "parts": [part(2)?, part(20)?] });
            w.at_the_desk(&format!("/v1/invoices/{bill}/installments"), parts).await?.done()?;
            kept();
            asks_by_itself(&mut w, "installment").await?;
            "installment"
        }
        Asked::Staff => {
            let bill = w.rents_a_locker(0, LOCKER).await?;
            kept();
            w.charge(0, LOCKER, Some(&bill)).await?.done()?;
            "staff"
        }
    };
    let waits = w.payments(0).await?.into_iter().next_back().context("no charge waits")?;
    ensure!(waits["cause"] == cause && waits["state"] == "sent", "no {cause} waits, so this story shows nothing: {waits}");
    ensure!(w.times_taken_from(0).await? == 1, "the charge does not wait, so this story shows nothing");

    let why = match news {
        News::Dispute => {
            w.bank(Event::Chargeback { payment: earlier, reason: "10.4 Other fraud".into() }).await?;
            "the bank questioned the card"
        }
        News::Fraud => {
            w.bank(Event::FraudReported { payment: earlier }).await?;
            "the card holder reported fraud"
        }
        News::CardGone => {
            w.card_is_gone(0).await?;
            "the card is gone"
        }
    };
    w.deliver().await?;
    w.bar(0, why)?;
    cloud.arrives();
    tokio::time::sleep(Duration::from_millis(300)).await;
    w.quiet().await?;
    ensure!(w.times_taken_from(0).await? == 1, "{asked:?} was charged although {why} before it was asked for");
    w.live_on(2, true).await?;
    ensure!(!w.lists_with(0).await?.is_empty(), "{why}, and the payer is on no list");
    w.a_person_ends_the_others().await?;
    ensure!(w.times_taken_from(0).await? == 1, "{asked:?} was charged by itself later, and nobody had decided");
    w.proven().await
}

#[tokio::test]
async fn a_dispute_stops_a_run_that_waits() -> Result<()> {
    news_stops(Asked::Run, News::Dispute).await
}

#[tokio::test]
async fn a_dispute_stops_a_retry_that_waits() -> Result<()> {
    news_stops(Asked::Retry, News::Dispute).await
}

#[tokio::test]
async fn a_dispute_stops_an_installment_that_waits() -> Result<()> {
    news_stops(Asked::Installment, News::Dispute).await
}

#[tokio::test]
async fn a_dispute_stops_a_staff_charge_that_waits() -> Result<()> {
    news_stops(Asked::Staff, News::Dispute).await
}

#[tokio::test]
async fn a_dispute_stops_a_debt_that_staff_charge() -> Result<()> {
    news_stops(Asked::StaffForDebt, News::Dispute).await
}

#[tokio::test]
async fn a_report_of_fraud_stops_a_run_that_waits() -> Result<()> {
    news_stops(Asked::Run, News::Fraud).await
}

#[tokio::test]
async fn a_report_of_fraud_stops_a_retry_that_waits() -> Result<()> {
    news_stops(Asked::Retry, News::Fraud).await
}

#[tokio::test]
async fn a_report_of_fraud_stops_an_installment_that_waits() -> Result<()> {
    news_stops(Asked::Installment, News::Fraud).await
}

#[tokio::test]
async fn a_report_of_fraud_stops_a_staff_charge_that_waits() -> Result<()> {
    news_stops(Asked::Staff, News::Fraud).await
}

#[tokio::test]
async fn a_report_of_fraud_stops_a_debt_that_staff_charge() -> Result<()> {
    news_stops(Asked::StaffForDebt, News::Fraud).await
}

#[tokio::test]
async fn a_card_that_is_gone_stops_a_run_that_waits() -> Result<()> {
    news_stops(Asked::Run, News::CardGone).await
}

#[tokio::test]
async fn a_card_that_is_gone_stops_a_retry_that_waits() -> Result<()> {
    news_stops(Asked::Retry, News::CardGone).await
}

#[tokio::test]
async fn a_card_that_is_gone_stops_an_installment_that_waits() -> Result<()> {
    news_stops(Asked::Installment, News::CardGone).await
}

#[tokio::test]
async fn a_card_that_is_gone_stops_a_staff_charge_that_waits() -> Result<()> {
    news_stops(Asked::Staff, News::CardGone).await
}

#[tokio::test]
async fn a_card_that_is_gone_stops_a_debt_that_staff_charge() -> Result<()> {
    news_stops(Asked::StaffForDebt, News::CardGone).await
}

/// Whoever charges the card after the news has seen it, and that is their decision.
async fn staff_charge_all_the_same(news: News) -> Result<()> {
    let Some((mut w, _)) = month_is_paid(At::Adyen).await? else { return Ok(()) };
    let payment = w.last_taken(0).await?;
    w.bank(if matches!(news, News::Dispute) { Event::Chargeback { payment, reason: "10.4 Other fraud".into() } } else { Event::FraudReported { payment } })
        .await?;
    w.deliver().await?;
    let bill = w.rents_a_locker(0, LOCKER).await?;
    w.charge(0, LOCKER, Some(&bill)).await?.done()?;
    w.quiet().await?;
    w.deliver().await?;
    ensure!(w.times_taken_from(0).await? == 2, "staff charged the card knowing of the {news:?}, and it did not go out once");
    w.proven().await
}

#[tokio::test]
async fn staff_who_know_of_a_dispute_can_charge() -> Result<()> {
    staff_charge_all_the_same(News::Dispute).await
}

#[tokio::test]
async fn staff_who_know_of_a_report_of_fraud_can_charge() -> Result<()> {
    staff_charge_all_the_same(News::Fraud).await
}

/// A charge waits, and the payer wants to pay the same on a page. One of the two takes it, never both.
#[tokio::test]
async fn a_page_and_a_charge_that_waits_take_it_once() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    let made = x.w.asks_for_link(0, "card", Habits::default()).await?;
    if made.status < 300 {
        let secret = made.body["url"].as_str().and_then(|u| u.split_once('#')).context("the link has no secret")?.1.to_string();
        let now = x.w.open_link(&secret).await?;
        if now["state"] == "ready" {
            x.w.on_page(now["url"].as_str().unwrap_or_default(), OnPage::Pays).await?;
            x.w.comes_back(&secret).await?;
        }
    } else {
        ensure!(made.status == 409, "asking for a link was answered {}: {}", made.status, made.body);
    }
    x.question_comes().await?;
    x.w.deliver().await?;
    x.w.days(3).await?;
    let locker = x.w.book().await?.charges.iter().filter(|c| c.amount == LOCKER).count();
    ensure!(locker == 1, "the locker was paid {locker} times, by a page and by the charge that waited");
    x.w.proven().await
}

/// The card is gone, which stops the charge. A person lets go of it, and the payer pays the same on a page. The question that comes after
/// that takes nothing.
#[tokio::test]
async fn a_page_is_paid_once_after_its_charge_was_stopped() -> Result<()> {
    let Some(mut x) = a_charge_waits().await? else { return Ok(()) };
    x.w.card_is_gone(0).await?;
    x.w.bar(0, "the card is gone")?;
    x.w.minutes(TWO_DAYS + 2)?;
    x.somebody_lets_go().await?;
    let link = x.w.link_to_pay(0, "card", Habits::default()).await?;
    let page = x.w.page_behind(&link).await?;
    ensure!(x.w.on_page(&page, OnPage::Pays).await?, "the page takes no card");
    x.w.comes_back(&link).await?;
    x.w.deliver().await?;
    x.question_comes().await?;
    x.w.days(3).await?;
    let locker = x.w.book().await?.charges.iter().filter(|c| c.amount == LOCKER).count();
    ensure!(locker == 1, "the locker was paid {locker} times after its charge was stopped");
    x.w.proven().await
}

/// A bank account that the payer saved on a page is charged by itself from then on. What the bank says about one debit
/// stops the next one that waits.
#[tokio::test]
async fn a_dispute_stops_the_next_debit_of_an_account_saved_on_a_page() -> Result<()> {
    if std::env::var("PROOF_PATH").is_err() {
        eprintln!("this story is about the functions, and is run with PROOF_PATH=aws");
        return Ok(());
    }
    let mut w = World::open(vec![Member::with_nothing()]).await?;
    let cloud = w.cloud().context("the functions were not started")?;
    w.open_page(w.account(0), "bank").await?;
    let token = "SAVED0".to_string();
    w.bank(Event::StoredOnPage { token: token.clone(), method: "sepadirectdebit".into(), last_four: "3000".into() }).await?;
    w.deliver().await?;
    let bill = w.rents_a_locker(0, LOCKER).await?;
    w.charge(0, LOCKER, Some(&bill)).await?.done()?;
    let debits = async |w: &World| Ok::<_, anyhow::Error>(w.book().await?.charges.into_iter().filter(|c| c.token == token).collect::<Vec<_>>());
    let first = debits(&w).await?.pop().context("the saved account was not charged, so this story shows nothing")?.psp;
    w.bank(Event::Settle { payment: first.clone() }).await?;
    w.deliver().await?;
    let run = w.preview().await?;
    cloud.post("payments", &[Post::Kept]);
    w.act(&run, json!({ "action": "start" })).await?;
    until("the debit of the run", async || Ok(w.payments(0).await?.len() == 2)).await?;
    w.until_quiet(Duration::from_secs(1)).await?;
    ensure!(debits(&w).await?.len() == 1, "the debit of the run does not wait, so this story shows nothing");
    w.bank(Event::Chargeback { payment: first, reason: "R10 Customer advises not authorized".into() }).await?;
    w.deliver().await?;
    cloud.arrives();
    tokio::time::sleep(Duration::from_millis(300)).await;
    w.quiet().await?;
    ensure!(debits(&w).await?.len() == 1, "the account was debited although the bank had questioned the one before");
    w.live_on(2, true).await?;
    w.a_person_ends_the_others().await?;
    ensure!(debits(&w).await?.len() == 1, "the account was debited by itself later, and nobody had decided");
    w.proven().await
}
