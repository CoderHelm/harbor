//! Something is asked of the provider once, and things go wrong around it.

use anyhow::{Result, ensure};

use crate::bank::{Back, Event, Next, State};
use crate::world::{PRICE, World};

#[derive(Clone, Debug)]
pub enum Asks {
    Charge,
    /// The money of this payment is given back.
    Refund(String),
}

impl Asks {
    /// The first member owes a month because the card was refused, or paid it and gets it back.
    pub async fn next(w: &mut World, refund: bool) -> Result<Self> {
        if !refund {
            w.next(0, vec![Next::Refuse("12".into())]).await?;
            w.bill().await?;
            return Ok(Asks::Charge);
        }
        w.bill().await?;
        // Harbor alone has to know what was given back already.
        w.bank(Event::RefundsUnchecked).await?;
        Ok(Asks::Refund(w.payment(0).await?["id"].as_str().unwrap_or_default().to_string()))
    }

    /// Staff press for it.
    pub async fn press(&self, w: &mut World) -> Result<bool> {
        match self {
            Asks::Charge => w.charge(0, PRICE, None).await?.went(),
            Asks::Refund(payment) => w.refund(0, payment, false).await,
        }
    }

    /// How often the provider did it, at all of its accounts together.
    pub async fn done(&self, w: &World) -> Result<usize> {
        let book = w.book().await?;
        Ok(match self {
            Asks::Charge => book.charges.iter().filter(|c| c.state == State::Taken).count(),
            Asks::Refund(_) => book.refunds.iter().filter(|r| r.state == Back::Given).count(),
        })
    }

    pub async fn once(&self, w: &World, when: &str) -> Result<()> {
        let done = self.done(w).await?;
        if done != 1 {
            let book = w.book().await?;
            anyhow::bail!("it was done {done} times {when}. The provider's book: {:#?} {:#?}", book.charges, book.refunds);
        }
        Ok(())
    }

    /// For weeks nobody hears a word from the provider, and then staff press for the same once more, as they
    /// would for something that Harbor says failed. In the end the provider's word comes.
    pub async fn is_done_once(&self, w: &mut World) -> Result<()> {
        w.nights_without_word(20).await?;
        self.once(w, "by Harbor itself").await?;
        self.press(w).await?;
        self.once(w, "after staff pressed again").await?;
        w.deliver().await?;
        w.days(2).await?;
        self.once(w, "after the provider's word came").await
    }

    /// The provider does it next and the answer never arrives, nor do those to the two questions that follow at once.
    pub async fn answer_is_lost(&self, w: &mut World) -> Result<()> {
        match self {
            Asks::Charge => w.next(0, vec![Next::LoseAnswer, Next::LoseRequest, Next::LoseRequest]).await?,
            Asks::Refund(_) => w.bank(Event::RefundsLost { many: 3, done: true }).await?,
        }
        self.press(w).await?;
        ensure!(self.done(w).await? == 1, "it was not done once, so this story shows nothing");
        Ok(())
    }
}
