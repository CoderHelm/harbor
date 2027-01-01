//! Months that nobody was billed for, and the two things a person can decide about them.

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::bank::State;
use crate::stopped::Saving;
use crate::world::{FINANCE, Member, PRICE, Reply, World, causes_between, list, number, string};

/// A line of the list, as the person who decides sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Unbilled {
    /// The member whose account it is.
    pub whose: usize,
    pub membership: String,
    /// The first day of it.
    pub month: String,
    pub amount: i64,
    /// The first and the last of the days that no bill has.
    pub days: (String, String),
    /// It is the fee on joining and not the days of the month.
    pub fee: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decides {
    ToBill,
    ToLetItGo,
}

impl Decides {
    pub(crate) fn asks(self, about: &Unbilled) -> (String, Value) {
        let path = format!("/v1/billing/unbilled/{}/{}", about.membership, about.month);
        let (path, mut body) = match self {
            Decides::ToBill => (format!("{path}/bill"), json!({ "amount_minor": about.amount })),
            Decides::ToLetItGo => (format!("{path}/let-go"), json!({ "amount_minor": about.amount, "reason": "Agreed with the manager" })),
        };
        if about.fee {
            body["joining_fee"] = true.into();
        }
        (path, body)
    }
}

impl World {
    /// Three members, and the run of March left the second of them out: Harbor tried by itself, came no further at
    /// them, and somebody let the month end without them.
    pub async fn with_one_left_out() -> Result<Self> {
        let mut w = World::open(vec![Member::card(); 3]).await?;
        w.leaves_out(&[1]).await?;
        w.paid_months([1, 0, 1]).await?;
        Ok(w)
    }

    /// The run of this month leaves these payers out in the same way.
    pub async fn leaves_out(&mut self, who: &[usize]) -> Result<()> {
        causes_between("this story refuses it", 6, 6 * who.len())?;
        let run = self.preview().await?;
        self.refuses_these(Saving::Bill, who).await?;
        self.act(&run, json!({ "action": "start" })).await?;
        self.gives_up_on(&run, i64::try_from(who.len())?).await?;
        self.act(&run, json!({ "action": "resume" })).await?;
        self.finished(&run).await?;
        self.refuses_nothing().await
    }

    /// The list of months that nobody was billed for.
    pub async fn not_billed(&self) -> Result<Vec<Unbilled>> {
        let said = self.get(&format!("/v1/billing/unbilled?club_id={}", self.club)).await?;
        let rows = list(&said["months"]);
        ensure!(number(&said, "/count") == i64::try_from(rows.len())?, "the list has another length than it says: {said}");
        let one = |l: &Value| {
            let whose = self.told.iter().position(|t| l["account_id"] == t.account.as_str()).with_context(|| format!("nobody here has this account: {l}"))?;
            Ok(Unbilled {
                whose,
                membership: string(l, "/membership_id"),
                month: string(l, "/month"),
                amount: number(l, "/amount_minor"),
                days: (string(l, "/from"), string(l, "/to")),
                fee: l["joining_fee"] == true,
            })
        };
        rows.iter().map(one).collect()
    }

    /// There is one month on the list, and it is this one.
    pub async fn only_waits(&self, whose: usize, month: &str) -> Result<Unbilled> {
        let all = self.not_billed().await?;
        let [one] = all.as_slice() else { anyhow::bail!("only {month} of Ada{whose} is not billed, and the list says {all:?}") };
        ensure!((one.whose, one.month.as_str(), one.amount) == (whose, month, PRICE), "{month} of Ada{whose} is not billed, and the list says {one:?}");
        Ok(one.clone())
    }

    /// One of the two at the desk, `FINANCE` or `MANAGER`, decides.
    pub async fn decides(&self, who: usize, what: Decides, about: &Unbilled) -> Result<Reply> {
        self.decides_once(who, what, about, &uuid::Uuid::new_v4().to_string()).await
    }

    /// The same press as every other one that has this key.
    pub async fn decides_once(&self, who: usize, what: Decides, about: &Unbilled, key: &str) -> Result<Reply> {
        let (path, body) = what.asks(about);
        self.send(who, "POST", &path, &[("idempotency-key", key.into())], Some(body)).await
    }

    /// Whatever a key sends is refused because it is a key, also when nothing else about it is right.
    pub async fn a_key_may_not_decide(&self, about: &Unbilled) -> Result<()> {
        for what in [Decides::ToBill, Decides::ToLetItGo] {
            let (path, body) = what.asks(about);
            for body in [body, json!({})] {
                let said = self.send(0, "POST", &path, &[Self::fresh_key()], Some(body.clone())).await?;
                ensure!(said.status == 403, "a key was not refused: {} with {body} was answered {}: {}", said.to, said.status, said.body);
            }
        }
        Ok(())
    }

    /// The club gave this up, so nobody has to pay it.
    pub fn is_let_go(&mut self, about: &Unbilled) {
        self.told[about.whose].forgiven += about.amount;
    }

    /// Staff charge the card for what is open.
    pub async fn is_charged_at_the_desk(&self, n: usize) -> Result<()> {
        let bill = self.bill_for(n).await?;
        self.charge(n, PRICE, Some(&bill)).await?.done().map(drop)
    }

    /// How many bills somebody ever got.
    pub async fn bills_of(&self, n: usize) -> Result<i64> {
        let (many,): (i64,) = sqlx::query_as("SELECT count(*) FROM billing.invoice WHERE account_id = $1::uuid AND kind = 'invoice'")
            .bind(self.account(n))
            .fetch_one(&self.pool)
            .await?;
        Ok(many)
    }

    /// How many months each of the first few paid, by the provider's own book.
    pub async fn paid_months<const N: usize>(&self, months: [i64; N]) -> Result<()> {
        let book = self.book().await?;
        for (n, months) in months.into_iter().enumerate() {
            let shopper = self.shopper(n);
            let paid: i64 = book.charges.iter().filter(|c| c.shopper == shopper && c.state == State::Taken).map(|c| c.amount).sum();
            ensure!(paid == months * PRICE, "Ada{n} paid {paid} and not {months} times {PRICE}");
        }
        Ok(())
    }

    /// One of the desk presses while the database keeps everybody from saving this, and Harbor lets go of it again a moment
    /// after `then`. Gives what they were told.
    pub async fn decides_while(&self, held: Saving, what: Decides, about: &Unbilled, then: impl Future<Output = Result<()>>) -> Result<Reply> {
        let hold = self.hold(held).await?;
        let meanwhile = async {
            self.who_waits(held).await?;
            then.await?;
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            hold.let_go().await
        };
        Ok(tokio::try_join!(self.decides(FINANCE, what, about), meanwhile)?.0)
    }
}
