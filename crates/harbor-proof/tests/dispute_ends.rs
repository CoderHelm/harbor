//! The payer disputes a month, and nobody ever tells Harbor how that ended. A person who looked at the provider says so. The
//! provider can still tell it later, and then its word counts, once.

use anyhow::{Context, Result, ensure};
use harbor_proof::bank::Event;
use harbor_proof::person::Press;
use harbor_proof::world::{Member, PRICE, World, causes, says};
use serde_json::{Value, json};

/// The club has this long to answer, and Harbor waits three days more for news.
const TO_ANSWER: i64 = 14;
/// The alarm of a dispute that has waited too long.
const ALARM: &str = "work that should be done is not";

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Won,
    Lost,
}

impl End {
    fn word(self) -> &'static str {
        if self == End::Won { "won" } else { "lost" }
    }

    fn owes(self) -> i64 {
        if self == End::Won { 0 } else { PRICE }
    }

    fn at_the_provider(self, payment: String) -> Event {
        if self == End::Won { Event::DisputeWon { payment } } else { Event::DisputeLost { payment } }
    }
}

struct Disputed {
    w: World,
    /// The payment in Harbor, and its number at the provider.
    id: String,
    there: String,
}

/// March is paid and disputed, and the provider says until when the club can answer.
async fn march_is_disputed() -> Result<Disputed> {
    let mut w = World::open(vec![Member::card()]).await?;
    w.bill().await?;
    w.deliver().await?;
    let id = w.payment(0).await?["id"].as_str().context("the payment has no number")?.to_string();
    let there = w.last_taken(0).await?;
    w.bank(Event::DaysToAnswer(TO_ANSWER)).await?;
    w.bank(Event::Chargeback { payment: there.clone(), reason: "13.1 Not provided".into() }).await?;
    w.bar(0, "the member disputed a charge on it")?;
    w.deliver().await?;
    let d = Disputed { w, id, there };
    ensure!(d.state().await? == "open", "the dispute did not arrive, so this story shows nothing");
    Ok(d)
}

impl Disputed {
    fn say(&self, end: End) -> Press {
        Press::new(format!("/v1/billing/failures/{}", self.id), json!({ "action": end.word(), "reason": "It says so at the provider" }))
    }

    async fn payment(&self) -> Result<Value> {
        self.w.get(&format!("/v1/payments/{}", self.id)).await
    }

    async fn state(&self) -> Result<String> {
        Ok(self.payment().await?["disputes"][0]["state"].as_str().unwrap_or_default().to_string())
    }

    /// Nobody can say it yet, and nothing changes when they try.
    async fn is_too_early(&self, when: &str) -> Result<()> {
        let who = self.w.sign_in().await?;
        for end in [End::Won, End::Lost] {
            let said = self.w.press(&who, &self.say(end)).await?;
            ensure!(said.status == 409, "{when} somebody could say that it was {}: {} {}", end.word(), said.status, said.body);
        }
        ensure!(self.state().await? == "open", "{when} it was refused, and the dispute is {}", self.state().await?);
        ensure!(self.w.owes(0).await? == 0, "{when} the dispute is open, and they owe {}", self.w.owes(0).await?);
        Ok(())
    }

    /// The last day to answer is more than three days ago. Harbor decides nothing by itself, and calls a person.
    async fn nobody_tells(&mut self) -> Result<()> {
        self.w.nights_without_word(16).await?;
        self.is_too_early("two days after the last day to answer").await?;
        causes(ALARM, 2)?;
        self.w.grumbles = &[ALARM];
        self.w.nights_without_word(2).await?;
        ensure!(self.state().await? == "open" && self.w.owes(0).await? == 0, "nobody said how it ended, and Harbor decided it");
        ensure!(!self.w.to_decide(0).await?.is_empty(), "nobody is told that the end of this dispute is missing");
        Ok(())
    }

    /// A person says it, once. No key can.
    async fn a_person_says(&mut self, end: End) -> Result<()> {
        let key = self.w.key(&["billing.read", "billing.write"]).await?;
        self.w.refused_to_a_key(&key, &self.say(end)).await?;
        ensure!(self.state().await? == "open", "a key was refused, and the dispute is {}", self.state().await?);
        let who = self.w.sign_in().await?;
        self.w.press(&who, &self.say(end)).await?.done()?;
        self.w.grumbles = &[];
        self.stands(end, "a person said it").await?;
        for again in [End::Won, End::Lost] {
            let said = self.w.press(&who, &self.say(again)).await?;
            ensure!(said.status == 409, "it was said already, and somebody could say {} once more: {} {}", again.word(), said.status, said.body);
        }
        self.stands(end, "somebody tried to say it again").await
    }

    /// The month is owed once or not at all, there is no credit, and nobody was charged again.
    async fn stands(&self, end: End, when: &str) -> Result<()> {
        let now = self.w.stands(0).await?;
        ensure!((now.owes, now.credit) == (end.owes(), 0), "{when}, it was {}, and they stand at {now:?}", end.word());
        ensure!(self.w.times_taken().await? <= 1 && self.w.book().await?.charges.len() == 1, "{when}, and the card was charged again");
        Ok(())
    }

    async fn ends(mut self, end: End) -> Result<()> {
        self.w.days(8).await?;
        self.stands(end, "eight days later").await?;
        self.w.proven().await
    }
}

/// A person said one thing, and later the provider tells the end, as it was said or the other way round. Its notice comes twice.
async fn the_provider_has_the_last_word(said: End, told: End) -> Result<()> {
    let mut d = march_is_disputed().await?;
    d.nobody_tells().await?;
    d.a_person_says(said).await?;
    d.w.days(2).await?;
    d.w.notices_come(2);
    d.w.bank(told.at_the_provider(d.there.clone())).await?;
    d.w.deliver().await?;
    d.stands(told, "the provider told it").await?;
    let look = says(&d.payment().await?);
    let who = look.contains(&format!(" recorded {} on ", said.word()));
    ensure!(who == (said != told), "somebody said {}, the provider said {}, and the payment says {look:?}", said.word(), told.word());
    d.ends(told).await
}

#[tokio::test]
async fn a_dispute_somebody_said_was_won_was_won() -> Result<()> {
    the_provider_has_the_last_word(End::Won, End::Won).await
}

#[tokio::test]
async fn a_dispute_somebody_said_was_won_was_lost() -> Result<()> {
    the_provider_has_the_last_word(End::Won, End::Lost).await
}

#[tokio::test]
async fn a_dispute_somebody_said_was_lost_was_lost() -> Result<()> {
    the_provider_has_the_last_word(End::Lost, End::Lost).await
}

#[tokio::test]
async fn a_dispute_somebody_said_was_lost_was_won() -> Result<()> {
    the_provider_has_the_last_word(End::Lost, End::Won).await
}

/// It ended at the provider, its notice is lost for good, and what a person says is all that Harbor ever hears.
async fn only_a_person_tells(end: End) -> Result<()> {
    let mut d = march_is_disputed().await?;
    d.w.bank(end.at_the_provider(d.there.clone())).await?;
    d.w.bank(Event::NoticesLost).await?;
    d.nobody_tells().await?;
    d.a_person_says(end).await?;
    d.ends(end).await
}

#[tokio::test]
async fn a_dispute_that_was_won_in_silence_is_over_once_somebody_says_so() -> Result<()> {
    only_a_person_tells(End::Won).await
}

#[tokio::test]
async fn a_dispute_that_was_lost_in_silence_is_over_once_somebody_says_so() -> Result<()> {
    only_a_person_tells(End::Lost).await
}

/// The club answered. A bank can take months over that, so nobody is called and nobody can say it for 120 days.
#[tokio::test]
async fn a_dispute_that_was_answered_waits_for_a_hundred_and_twenty_days() -> Result<()> {
    let mut d = march_is_disputed().await?;
    d.w.bank(Event::DisputeAnswered { payment: d.there.clone() }).await?;
    d.w.deliver().await?;
    d.w.nights_without_word(18).await?;
    d.is_too_early("eighteen days after it was answered").await?;
    d.w.is_down_for(101).await?;
    d.is_too_early("a hundred and nineteen days after it was answered").await?;
    causes(ALARM, 2)?;
    d.w.grumbles = &[ALARM];
    d.w.nights_without_word(2).await?;
    d.a_person_says(End::Won).await?;
    d.w.bank(Event::DisputeWon { payment: d.there.clone() }).await?;
    d.w.deliver().await?;
    d.stands(End::Won, "the provider told it").await?;
    d.w.proven().await
}
