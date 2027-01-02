//! A club that still has its system from before. That one charges, Harbor follows, and payers and
//! then the club change hands by Harbor's own steps, as docs/moving describes them.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};

use crate::bank::{Event, LISTS};
use crate::checks::{Bar, Payer};
use crate::old::{Account, Charged, KEY as OLD_KEY, export, next_month};
use crate::person::Press;
use crate::relay::Cut;
use crate::world::{FINANCE, KEY, MERCHANT, Member, PRICE, Reply, World, list, number, shopper, string, token};

pub struct Before {
    pub accounts: Vec<Account>,
    /// The provider that holds the cards, as its files name it.
    pub(crate) at: &'static str,
    the_move: String,
    /// Every time some of them changed hands, with who they were.
    turns: Vec<(String, Vec<usize>)>,
    /// Nobody can say yet how the last debits there ended.
    last_open: bool,
}

impl Before {
    /// Its book before it bills anybody in the story.
    pub(crate) fn of(members: &[Member]) -> Self {
        let accounts = members
            .iter()
            .enumerate()
            .map(|(n, m)| Account {
                token: token(n),
                shopper: shopper(n),
                bank: m.method != "visa",
                last_four: format!("100{n}"),
                price: PRICE,
                through: NaiveDate::from_ymd_opt(2031, 2, 28).unwrap_or_default(),
                on: true,
                open: 0,
                charged: Vec::new(),
            })
            .collect();
        Self { accounts, at: "adyen", the_move: String::new(), turns: Vec::new(), last_open: false }
    }

    pub(crate) fn files(&self, today: NaiveDate) -> Vec<(&'static str, String)> {
        export(&self.accounts, self.at, MERCHANT, today)
    }
}

/// What may be open when somebody confirms a handover in these stories. Anything else stops the
/// story, because it could be the very thing that charges somebody twice or not at all.
const AGREED: &[&str] = &[];

/// How a handover went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The old system was told to stop before somebody said that it had.
    Really,
    /// Somebody said so, and its next run is still on.
    Forgotten,
}

impl World {
    /// The club as it is while the system from before runs it. That one has billed March.
    pub async fn open_beside(members: Vec<Member>) -> Result<Self> {
        let old = Before::of(&members);
        let mut w = Self::begin(members, Some(old)).await?;
        w.bills_march_there().await?;
        Ok(w)
    }

    /// The old system bills March, Harbor reads its files, and somebody begins the move.
    pub(crate) async fn bills_march_there(&mut self) -> Result<()> {
        self.is_charged_there().await?;
        self.deliver().await.context("the notices of that run")?;
        self.follow().await.context("bringing the files of that run")?;
        self.plans_the_move().await
    }

    /// Only the system from before charges anybody here, and it bills March.
    pub(crate) async fn is_charged_there(&mut self) -> Result<()> {
        for n in 0..self.told.len() {
            self.only_the_old_system_charges(n)?;
        }
        self.old_run().await.context("the first run of the old system")
    }

    /// Somebody begins to bring the club over by the steps that Harbor has for it.
    pub(crate) async fn plans_the_move(&mut self) -> Result<()> {
        let start = json!({ "name": "Tidewater North", "club_id": self.club, "source": "old", "size": "small", "switch_on": self.today()?, "billing_day": 1, "lead": "Rowan" });
        let started = self.post("/v1/moves", start).await?.done()?;
        self.old_mut()?.the_move = string(&started, "/id");
        Ok(())
    }

    fn before(&self) -> Result<&Before> {
        self.old.as_ref().context("this story has no system from before")
    }

    fn old_mut(&mut self) -> Result<&mut Before> {
        self.old.as_mut().context("this story has no system from before")
    }

    fn only_the_old_system_charges(&mut self, n: usize) -> Result<()> {
        self.told[n].with_harbor = false;
        let bar = Bar {
            shopper: self.shopper(n),
            token: None,
            from: self.clock.now()?,
            until: None,
            asked_by: Some(KEY.into()),
            why: "the old system charges them".into(),
        };
        self.bars.push(bar);
        Ok(())
    }

    // ------------------------------------------------------------- the old system

    /// It asks the provider for a month. The same month has the same key, so it never takes one twice.
    pub async fn old_asks(&self, n: usize, (first, last): (NaiveDate, NaiveDate)) -> Result<Charged> {
        let (a, on) = (&self.before()?.accounts[n], self.today()?);
        let reference = format!("OLD-{n}-{}", first.format("%Y%m"));
        let body = json!({
            "merchantAccount": MERCHANT, "amount": { "value": a.price, "currency": "USD" }, "reference": reference, "shopperReference": a.shopper,
            "paymentMethod": { "storedPaymentMethodId": a.token }, "shopperInteraction": "ContAuth", "recurringProcessingModel": "Subscription",
        });
        let said = self.asks_as_the_other_system(&reference, &body).await?;
        let paid = matches!(string(&said, "/resultCode").as_str(), "Authorised" | "Received");
        Ok(Charged { first, last, on, amount: a.price, paid, psp: string(&said, "/pspReference") })
    }

    /// Sends a charge with the key of the old system, and gives what the provider said.
    pub(crate) async fn asks_as_the_other_system(&self, key: &str, body: &Value) -> Result<Value> {
        let to = format!("{}/checkout/v72/payments", self.provider.url);
        let said = self.http.post(to).header("x-api-key", OLD_KEY).header("idempotency-key", key).json(body).send().await?;
        ensure!(said.status().is_success(), "the old system was told {}", said.status());
        Ok(said.json().await?)
    }

    pub fn old_books(&mut self, n: usize, c: Charged) -> Result<()> {
        if self.told[n].with_harbor && c.paid {
            self.told[n].taken_wrongly += c.amount;
        }
        self.old_mut()?.accounts[n].bill(c);
        Ok(())
    }

    /// Its run for this month, for everybody it still charges.
    pub async fn old_run(&mut self) -> Result<()> {
        let today = self.today()?;
        for n in 0..self.members.len() {
            if let Some(month) = self.before()?.accounts[n].due(today) {
                let c = self.old_asks(n, month).await?;
                if c.paid && self.before()?.accounts[n].bank {
                    // It calls a debit paid at once, so the money has to arrive.
                    self.bank(Event::Settle { payment: c.psp.clone() }).await?;
                }
                self.old_books(n, c)?;
            }
        }
        self.month_is_billed()
    }

    /// Somebody there presses the button for the payer's next month, whoever charges them now.
    pub async fn old_staff_press(&mut self, n: usize) -> Result<()> {
        let c = self.old_asks(n, self.next_there(n)?).await?;
        self.old_books(n, c)
    }

    pub fn next_there(&self, n: usize) -> Result<(NaiveDate, NaiveDate)> {
        Ok(next_month(self.before()?.accounts[n].through))
    }

    /// Harbor reads what the old system holds today.
    pub async fn follow(&self) -> Result<()> {
        self.bring(self.before()?.files(self.today()?)).await
    }

    // ------------------------------------------------------------- changing hands

    /// Lets days pass until this one. Without notices, the provider keeps them.
    pub async fn until(&mut self, day: &str, notices: bool) -> Result<()> {
        let day: NaiveDate = day.parse()?;
        while self.today()? < day {
            if notices {
                self.days(1).await?;
            } else {
                self.nights_without_word(1).await?;
            }
        }
        Ok(())
    }

    async fn cards_are_looked_up(&self) -> Result<()> {
        let path = format!("/v1/clubs/{}/proving", self.club);
        // One that is running already is as good.
        self.post_as(FINANCE, &path, json!({ "action": "start" })).await?.went()?;
        for _ in 0..600 {
            let now = self.get(&path).await?;
            match string(&now, "/last/state").as_str() {
                "done" => return Ok(()),
                "stopped" => bail!("looking the cards up stopped: {now}"),
                _ => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
        bail!("looking the cards up did not end in a minute")
    }

    /// How looking the cards up stands: `running`, `stopped` or `done`.
    async fn looking_up_is(&self) -> Result<String> {
        Ok(string(&self.get(&format!("/v1/clubs/{}/proving", self.club)).await?, "/last/state"))
    }

    /// Harbor went down while it looked the cards up, and somebody does not want to wait until it goes on. They stop it, so
    /// that it can begin anew.
    async fn nobody_waits_for_the_cards(&self) -> Result<()> {
        for _ in 0..100 {
            if self.looking_up_is().await? != "running" {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let said = self.post_as(FINANCE, &format!("/v1/clubs/{}/proving", self.club), json!({ "action": "stop" })).await?;
        ensure!(said.went()? || self.looking_up_is().await? != "running", "nobody can stop looking the cards up: {} {}", said.status, said.body);
        eprintln!("somebody stopped looking the cards up after the power was cut");
        Ok(())
    }

    /// The power is cut while the provider is asked which cards it holds, and nobody presses anything afterwards.
    pub async fn cards_are_looked_up_through_a_power_cut(&mut self) -> Result<()> {
        self.signed_in(0).await?;
        self.bank(Event::ChargesWait { token: LISTS.into(), on: true }).await?;
        self.post_as(FINANCE, &format!("/v1/clubs/{}/proving", self.club), json!({ "action": "start" })).await?.done()?;
        self.comes_to_the_door(LISTS).await?;
        self.power_cut().await?;
        self.bank(Event::ChargesWait { token: LISTS.into(), on: false }).await?;
        self.start().await?;
        ensure!(self.looking_up_is().await? == "running", "the cards were looked up before the power was cut, so this story shows nothing");
        // A question that never came back is asked again after a quarter of an hour.
        self.minutes(16)?;
        self.database_follows().await?;
        self.nightly().await?;
        // A server looks for what is left once a minute.
        for _ in 0..900 {
            if self.looking_up_is().await? == "done" {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("NOBODY GOES ON looking the cards up after the power was cut, and it is still {}", self.looking_up_is().await?)
    }

    /// Whom a handover is about, or everybody who is not with Harbor yet. A company goes with the
    /// member it pays for.
    fn with_companies(&self, who: Option<&[usize]>) -> Vec<usize> {
        let theirs = |n: usize| who.map_or(!self.told[n].with_harbor, |w| w.contains(&n) || self.told[n].pays_for.is_some_and(|m| w.contains(&m)));
        (0..self.told.len()).filter(|n| theirs(*n)).collect()
    }

    /// The handover that is under way, or a new one, once Harbor runs these people.
    async fn turned(&self, who: Option<&[usize]>) -> Result<String> {
        let path = format!("/v1/moves/{}", self.before()?.the_move);
        let what = if who.is_some() { "people" } else { "club" };
        let open = |m: &Value| {
            list(&m["turns"])
                .iter()
                .find(|t| t["what"] == what && t["confirmed_at"].is_null() && matches!(string(t, "/state").as_str(), "switching" | "switched"))
                .cloned()
        };
        if open(&self.get(&path).await?).is_none() {
            let people: Vec<&String> = who.unwrap_or_default().iter().map(|n| &self.told[*n].person).collect();
            let body = if who.is_some() { json!({ "what": what, "who": { "people": people } }) } else { json!({ "what": what }) };
            self.post_as(FINANCE, &format!("{path}/turns"), body).await?.done()?;
        }
        for _ in 0..600 {
            let now = self.get(&path).await?;
            let turn = open(&now).with_context(|| format!("the switch did not happen: {}", now["turns"]))?;
            if turn["state"] == "switched" {
                return Ok(string(&turn, "/id"));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("the switch did not happen in a minute")
    }

    /// Harbor runs these people from now on, and nobody has confirmed yet that the old system stopped.
    pub async fn switch(&mut self, who: Option<&[usize]>) -> Result<String> {
        self.cards_are_looked_up().await.context("looking the cards up")?;
        self.nobody_shares_a_bill().await?;
        self.who_pays_is_right(None).await?;
        self.gates_are_passed(who).await?;
        self.turned(who).await.context("switching")
    }

    /// No file of these stories says who shares a bill, so somebody who has just signed in says that nobody does. Harbor
    /// charges nobody before that is said.
    async fn nobody_shares_a_bill(&self) -> Result<()> {
        let last: Option<String> = sqlx::query_scalar(
            "SELECT id::text FROM platform.import_batch WHERE source = 'old' AND state = 'done' AND whole AND platform.shares_open('old') = 'not_said' ORDER BY finished_at DESC, id DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(last) = last else { return Ok(()) };
        let who = self.sign_in().await?;
        self.press(&who, &Press::new(format!("/v1/imports/{last}/nobody-shares"), json!({ "name": "Rowan" }))).await?.done().map(drop)
    }

    /// Harbor asks a person wherever it would charge others than the files say. In these stories that is only right where the
    /// story let somebody else pay a part, and nothing else may differ.
    async fn who_pays_is_right(&self, turn: Option<&str>) -> Result<()> {
        let path = format!("/v1/moves/{}/who-pays", self.before()?.the_move);
        let all = self.get(&format!("{path}{}", turn.map(|t| format!("?turn={t}")).unwrap_or_default())).await?;
        let mut keys = Vec::new();
        for a in list(&all["memberships"]).iter().filter(|a| a["reason"].is_null()) {
            let shared = self.told.iter().any(|t| a["person_id"] == t.person && t.monthly != PRICE);
            ensure!(shared && a["says"] == json!(["payer"]) && a["import_minor"] == a["harbor_minor"], "Harbor would charge others than the files say: {a}");
            keys.push(a["key"].clone());
        }
        if keys.is_empty() {
            return Ok(());
        }
        let body = json!({ "keys": keys, "reason": "Somebody else pays a part since", "turn": turn });
        self.post_as(FINANCE, &path, body).await?.done().map(drop)
    }

    /// A whole club moves once somebody answered for every gate.
    async fn gates_are_passed(&self, who: Option<&[usize]>) -> Result<()> {
        if who.is_some() {
            return Ok(());
        }
        let the_move = format!("/v1/moves/{}", self.before()?.the_move);
        for gate in ["data", "billing", "payments", "staff", "back"] {
            let why = json!({ "reason": "This story is about the payments only" });
            self.send(FINANCE, "PUT", &format!("{the_move}/gates/{gate}/pass"), &[], Some(why)).await?.went()?;
        }
        Ok(())
    }

    /// The payers somebody has to take off the old system before they confirm.
    pub async fn comes_with(&self, turn: &str) -> Result<Vec<String>> {
        let off = self.get(&format!("/v1/moves/{}/turns/{turn}/payers", self.before()?.the_move)).await?;
        Ok(list(&off).iter().map(|p| string(p, "/name")).collect())
    }

    /// Whoever hands them over cannot say how the last debits in the old system ended.
    pub fn nobody_knows_the_last_debits(&mut self) -> Result<()> {
        self.old_mut()?.last_open = true;
        Ok(())
    }

    /// How a payer stands on the list of the last handover.
    async fn last_there(&self, n: usize) -> Result<Value> {
        let (turn, _) = self.before()?.turns.last().context("nobody was handed over")?;
        let all = self.get(&format!("/v1/moves/{}/turns/{turn}/payers", self.before()?.the_move)).await?;
        list(&all).iter().find(|p| p["person_id"] == self.told[n].person.as_str()).cloned().with_context(|| format!("Ada{n} is not on the list: {all}"))
    }

    /// Harbor says at a payer that it bills them nothing yet, and how much fell due meanwhile.
    pub async fn waits_for_the_last_debit(&self, n: usize, due: i64) -> Result<()> {
        let said = self.last_there(n).await?;
        ensure!(said["last_charge"] == "open" && said["held"] == true, "nobody knows how their last debit there ended, and the page says: {said}");
        ensure!(number(&said, "/held_minor") == due, "{due} fell due for them meanwhile, and the page says: {said}");
        Ok(())
    }

    pub async fn waits_for_nothing(&self, n: usize) -> Result<()> {
        let said = self.last_there(n).await?;
        ensure!(said["held"] == false && number(&said, "/held_minor") == 0, "nothing of them is open there any more, and the page says: {said}");
        Ok(())
    }

    /// Somebody says that the last debit of a payer there has ended, or on which day it will have. A key may not.
    pub async fn the_last_debit_ended(&self, n: usize, until: Option<&str>) -> Result<()> {
        let (turn, _) = self.before()?.turns.last().context("nobody was handed over")?;
        let path = format!("/v1/moves/{}/turns/{turn}/last-charges", self.before()?.the_move);
        let who = self.last_there(n).await?["id"].clone();
        let what = json!({ "payers": [who], "settled": until.is_none(), "until": until, "reason": "The bank says so" });
        let key = self.send(0, "PUT", &path, &[Self::fresh_key()], Some(what.clone())).await?;
        ensure!(key.status == 403, "a key said how a debit ended, and was answered {} {}", key.status, key.body);
        self.send(FINANCE, "PUT", &path, &[Self::fresh_key()], Some(what)).await?.done().map(drop)
    }

    /// Takes back a switch that nobody confirmed. The old system never stopped.
    pub async fn unswitch(&self, turn: &str) -> Result<()> {
        let the_move = format!("/v1/moves/{}", self.before()?.the_move);
        self.presses_back(turn).await?.done()?;
        for _ in 0..600 {
            if list(&self.get(&the_move).await?["turns"]).iter().any(|t| t["id"] == turn && t["state"] == "back") {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("going back did not end in a minute")
    }

    /// Presses Go back. Whoever does it says that the old system has the list of shared bills, when there is one.
    async fn presses_back(&self, turn: &str) -> Result<Reply> {
        let path = format!("/v1/moves/{}/turns/{turn}", self.before()?.the_move);
        let mut body = json!({ "reason": "The desk could not work" });
        let shared = self.send(FINANCE, "GET", &format!("{path}/shares"), &[], None).await?;
        if shared.went()? && !list(&shared.body["shares"]).is_empty() {
            body["shares"] = shared.body["mark"].clone();
        }
        self.post_as(FINANCE, &format!("{path}/back"), body).await
    }

    /// What a key asks of a switch. The answer to each has to be that it may not.
    pub async fn a_key_may_not_switch(&self, n: usize, turn: Option<&str>) -> Result<()> {
        let the_move = format!("/v1/moves/{}", self.before()?.the_move);
        let mut asks = vec![(format!("{the_move}/turns"), json!({ "what": "people", "who": { "people": [self.told[n].person] } }))];
        if let Some(turn) = turn {
            let taken_on = json!([{ "account_id": self.account(n), "membership_id": null, "problem": "no_method" }]);
            asks = vec![
                (format!("{the_move}/turns/{turn}/off"), json!({ "payers": 1 })),
                (format!("{the_move}/turns/{turn}/confirm"), json!({ "payers": 1 })),
                (format!("{the_move}/who-pays"), json!({ "keys": ["M0"], "reason": "Looked at", "turn": turn })),
                (format!("{the_move}/turns/{turn}/back"), json!({ "reason": "The desk could not work" })),
                (format!("/v1/clubs/{}/moving/exceptions", self.club), json!({ "accept": taken_on, "note": "Looked at", "turn": turn })),
            ];
        }
        for (path, body) in asks {
            let said = self.send(0, "POST", &path, &[Self::fresh_key()], Some(body)).await?;
            ensure!(said.status == 403, "a key was not refused: {} was answered {}: {}", said.to, said.status, said.body);
        }
        Ok(())
    }

    /// Hands some payers over, or the whole club, and can be begun again after it was cut off.
    pub async fn hand_over(&mut self, who: Option<&[usize]>, stop: Stop) -> Result<()> {
        self.cards_are_looked_up().await.context("looking the cards up")?;
        self.nobody_shares_a_bill().await?;
        self.who_pays_is_right(None).await?;
        self.gates_are_passed(who).await?;
        let turn = self.turned(who).await.context("switching")?;
        self.harbor_charges_them(who, turn, stop, false).await
    }

    /// Hands a few payers over whose cards the provider does not show Harbor. Somebody who has just signed in takes on
    /// each of them by name, once to switch and once to confirm, and that Harbor cannot see there whom the old system charges.
    /// Nothing else may be open.
    pub async fn hand_over_by_name(&mut self, who: &[usize]) -> Result<()> {
        self.nobody_shares_a_bill().await?;
        self.who_pays_is_right(None).await?;
        let the_move = format!("/v1/moves/{}", self.before()?.the_move);
        let people: Vec<&String> = who.iter().map(|n| &self.told[*n].person).collect();
        let switch = json!({ "what": "people", "who": { "people": people } });
        let said = self.post_as(FINANCE, &format!("{the_move}/turns"), switch).await?;
        ensure!(
            said.status == 409 && who.iter().all(|n| said.body.to_string().contains(&self.told[*n].name)),
            "cards nobody has looked up stop a switch: {} {}",
            said.status,
            said.body
        );
        for n in who {
            let why = json!({ "about": "payer", "key": self.told[*n].person, "reason": "Their card was looked up by hand at the provider" });
            self.post_as(FINANCE, &format!("{the_move}/reasons"), why).await?.done()?;
        }
        let turn = self.turned(Some(who)).await.context("switching")?;
        self.harbor_charges_them(Some(who), turn, Stop::Really, true).await
    }

    /// The old system stops charging them, somebody confirms that, and from then on Harbor charges.
    async fn harbor_charges_them(&mut self, who: Option<&[usize]>, turn: String, stop: Stop, by_name: bool) -> Result<()> {
        let the_move = format!("/v1/moves/{}", self.before()?.the_move);
        let theirs: Vec<usize> = self.with_companies(who);
        if stop == Stop::Really {
            for n in &theirs {
                if let Some(a) = self.old_mut()?.accounts.get_mut(*n) {
                    a.on = false;
                }
            }
        }
        let made_at = self.nothing_is_billed_there(&turn).await.context("saying that all are off there")?;
        self.say_who_billed(&format!("{the_move}/turns/{turn}/unbilled")).await.context("saying who billed the last days")?;
        self.take_on_what_is_open(who.map(|_| turn.as_str()), by_name, &theirs).await?;
        let off = self.get(&format!("{the_move}/turns/{turn}/payers")).await?;
        let mut confirm = json!({ "payers": list(&off).len(), "made_at": made_at });
        if !self.before()?.last_open {
            confirm["settled"] = "The bank shows that every one of them arrived".into();
        }
        self.post_as(FINANCE, &format!("{the_move}/turns/{turn}/confirm"), confirm).await?.done()?;
        let now = self.clock.now()?;
        for n in &theirs {
            self.told[*n].with_harbor = true;
            for b in self.bars.iter_mut().filter(|b| b.shopper == self.told[*n].shopper && b.asked_by.is_some() && b.until.is_none()) {
                b.until = Some(now);
            }
        }
        self.old_mut()?.turns.push((turn, theirs));
        Ok(())
    }

    /// The time by the clock that Harbor compares the files with.
    pub async fn database_time(&self) -> Result<DateTime<Utc>> {
        Ok(sqlx::query_scalar("SELECT clock_timestamp()").fetch_one(&self.pool).await?)
    }

    /// Somebody says that the old system bills none of them any more.
    pub async fn all_are_off_there(&self, turn: &str) -> Result<()> {
        let path = format!("/v1/moves/{}/turns/{turn}", self.before()?.the_move);
        let off = self.get(&format!("{path}/payers")).await?;
        self.post_as(FINANCE, &format!("{path}/off"), json!({ "payers": list(&off).len() })).await?.done().map(drop)
    }

    /// Somebody confirms before they may, with files that were made at this time. Harbor says why not, and charges nobody,
    /// also when somebody asks it to.
    pub async fn confirms_too_early(&self, turn: &str, made_at: DateTime<Utc>, why: &str) -> Result<()> {
        let the_move = format!("/v1/moves/{}", self.before()?.the_move);
        let path = format!("{the_move}/turns/{turn}");
        let off = self.get(&format!("{path}/payers")).await?;
        let said = self.post_as(FINANCE, &format!("{path}/confirm"), json!({ "payers": list(&off).len(), "made_at": made_at })).await?;
        ensure!(said.status != 200, "SOMEBODY CONFIRMED TOO EARLY, and Harbor may charge whom the old system charges: {}", said.body);
        ensure!(said.status == 409 && string(&said.body, "/detail").contains(why), "it was refused for another reason: {} {}", said.status, said.body);
        let now = self.get(&the_move).await?;
        let open = list(&now["turns"]).iter().any(|t| t["id"] == turn && t["confirmed_at"].is_null());
        ensure!(open, "it was refused, and the switch counts as confirmed: {}", now["turns"]);
        for n in 0..self.members.len() {
            self.harbor_tries_to_charge(n).await?;
        }
        let taken = self.book().await?.charges.iter().filter(|c| c.asked_by == KEY).count();
        ensure!(taken == 0, "it was refused, and Harbor asked for {taken} charges");
        Ok(())
    }

    /// Somebody says that the old system bills none of them any more, and loads all its files once more, as they are after
    /// that. Gives when these were made, which they do not say themselves.
    async fn nothing_is_billed_there(&self, turn: &str) -> Result<DateTime<Utc>> {
        self.all_are_off_there(turn).await?;
        let made_at = self.database_time().await?;
        self.follow().await.context("bringing the files that were made after that")?;
        self.who_pays_is_right(Some(turn)).await?;
        Ok(made_at)
    }

    /// Answers from the old system's own book, as somebody with its report would.
    async fn say_who_billed(&self, path: &str) -> Result<()> {
        for u in list(&self.get(path).await?).iter().filter(|u| u["reason"].is_null()) {
            let n = self.told.iter().position(|t| u["person_id"] == t.person).context("somebody unknown has days nobody billed")?;
            let through = self.before()?.accounts[n].through;
            let to: NaiveDate = string(u, "/to").parse()?;
            let body = json!({ "memberships": [u["membership_id"]], "reason": "The report of its last run", "through": (through >= to).then_some(through) });
            self.send(FINANCE, "PUT", path, &[], Some(body)).await?.done()?;
        }
        Ok(())
    }

    async fn take_on_what_is_open(&self, turn: Option<&str>, by_name: bool, who: &[usize]) -> Result<()> {
        let club = format!("/v1/clubs/{}/moving", self.club);
        let open = self.get(&format!("{club}/open?limit=200{}", turn.map(|t| format!("&turn={t}")).unwrap_or_default())).await?;
        // The answer is a list, or a page of one.
        let open = open.as_array().or_else(|| open["open"].as_array()).or_else(|| open["people"].as_array()).cloned().unwrap_or_default();
        let left: Vec<&Value> = open.iter().filter(|o| o["accepted_by"].is_null()).collect();
        if left.is_empty() {
            return Ok(());
        }
        eprintln!("open before the handover: {left:#?}");
        // Whom the old system charges cannot be seen at Stripe, which is a risk of the club and stands there once.
        let unseen = |o: &Value| o["problem"] == "old_charges_unseen" && o["account_id"].is_null();
        let theirs = |o: &Value| o["problem"] == "unproven" && who.iter().any(|n| o["account_id"] == self.told[*n].account);
        if by_name {
            ensure!(left.iter().filter(|o| unseen(o)).count() == 1, "Harbor does not say once that it cannot see whom the old system charges");
        }
        let named = |o: &Value| by_name && (unseen(o) || theirs(o));
        let strange: Vec<String> = left.iter().filter(|o| !named(o)).map(|o| string(o, "/problem")).filter(|p| !AGREED.contains(&p.as_str())).collect();
        ensure!(strange.is_empty(), "nobody agreed that these may be open before a handover: {strange:?}");
        let accept: Vec<Value> =
            left.iter().map(|o| json!({ "account_id": o["account_id"], "membership_id": o["membership_id"], "problem": o["problem"] })).collect();
        let note = if by_name { "A small first group, whose payouts are compared by hand every day" } else { "Looked at with the member" };
        self.post_as(FINANCE, &format!("{club}/exceptions"), json!({ "accept": accept, "note": note, "turn": turn })).await?.done().map(drop)
    }

    /// Hands over while the power goes at one of the statements, and then again. Gives whether it went.
    pub async fn hand_over_through_a_power_cut(&mut self, who: Option<&[usize]>, cut: Cut) -> Result<bool> {
        self.signed_in(0).await?;
        let relay = self.relay.clone();
        relay.cut(Some(cut));
        let done = tokio::select! {
            _ = relay.went_off(Duration::from_secs(120)) => None,
            done = self.hand_over(who, Stop::Really) => Some(done),
        };
        let off = relay.went_off(Duration::ZERO).await;
        self.power_cut().await?;
        self.start().await?;
        match done {
            Some(Ok(())) => {}
            Some(Err(e)) if !off => return Err(e),
            _ => {
                // The answer to the last step may be all that was lost.
                if !self.confirmed(who).await? {
                    self.nobody_waits_for_the_cards().await?;
                    self.hand_over(who, Stop::Really).await?;
                }
            }
        }
        Ok(off)
    }

    /// Whether Harbor already has the word that the old system stopped, and notes it for the story.
    async fn confirmed(&mut self, who: Option<&[usize]>) -> Result<bool> {
        let the_move = self.get(&format!("/v1/moves/{}", self.before()?.the_move)).await?;
        let what = if who.is_some() { "people" } else { "club" };
        let turn =
            list(&the_move["turns"]).iter().find(|t| t["what"] == what && t["state"] == "switched" && !t["confirmed_at"].is_null()).map(|t| string(t, "/id"));
        let Some(turn) = turn.filter(|t| self.old.as_ref().is_some_and(|o| o.turns.iter().all(|(id, _)| id != t))) else { return Ok(false) };
        let theirs: Vec<usize> = self.with_companies(who);
        // The moment it was confirmed is known only to the second, so the next one counts.
        let now = self.clock.now()?;
        for n in &theirs {
            self.told[*n].with_harbor = true;
            for b in self.bars.iter_mut().filter(|b| b.shopper == self.told[*n].shopper && b.asked_by.is_some() && b.until.is_none()) {
                b.until = Some(now);
            }
        }
        self.old_mut()?.turns.push((turn, theirs));
        Ok(true)
    }

    /// How many statements a handover takes.
    pub async fn statements_to_hand_over(&mut self, who: Option<&[usize]>) -> Result<u64> {
        self.signed_in(0).await?;
        let before = self.relay.statements();
        self.hand_over(who, Stop::Really).await?;
        Ok(self.relay.statements() - before)
    }

    /// Presses Go back while money of one payer is on its way. Harbor has to refuse it, for that
    /// reason and with their name. Any other answer ends the story.
    pub async fn going_back_waits_for(&self, n: usize) -> Result<()> {
        let (turn, _) = self.before()?.turns.last().context("nobody was handed over")?;
        let said = self.presses_back(turn).await?;
        ensure!(!said.went()?, "they were given back while the money of {} was on its way", self.told[n].name);
        let why = string(&said.body, "/detail");
        let right = said.status == 409 && why.contains("on their way") && why.contains(&self.told[n].name);
        ensure!(right, "going back was refused for another reason than the money of {}: {} {}", self.told[n].name, said.status, said.body);
        Ok(())
    }

    pub(crate) fn last_turn(&self) -> Result<&str> {
        Ok(&self.before()?.turns.last().context("nobody was handed over")?.0)
    }

    /// Presses Go back when it is open what Harbor says, and gives whether it did it.
    pub async fn ask_to_give_back(&self) -> Result<bool> {
        let (turn, _) = self.before()?.turns.last().context("nobody was handed over")?;
        self.presses_back(turn).await?.went()
    }

    /// Every handover that Harbor still runs is asked back while a payment has no answer. Harbor has to refuse, and to
    /// name whose payment it is.
    pub async fn may_not_go_back_for(&self, n: usize) -> Result<()> {
        ensure!(!self.before()?.turns.is_empty(), "nobody was handed over");
        for (turn, _) in &self.before()?.turns {
            let said = self.presses_back(turn).await?;
            ensure!(said.status == 409, "a payment has no answer, and going back was answered {}: {}", said.status, said.body);
            let text = said.body.to_string();
            ensure!(text.contains("still on their way") && text.contains(&self.told[n].name), "the refusal does not name {}: {text}", self.told[n].name);
        }
        Ok(())
    }

    /// Somebody else is to pay for a membership from today on. Gives whether Harbor let them.
    pub async fn changes_payer(&self, n: usize, payer: usize) -> Result<bool> {
        let sql = "SELECT id::text, version FROM memberships.membership WHERE account_id = $1::uuid";
        let (id, version): (String, i32) = sqlx::query_as(sql).bind(self.account(n)).fetch_one(&self.pool).await?;
        let change = json!({ "kind": "change_payer", "payer_id": self.told[payer].person, "reason": "They pay from now on" });
        let said = self.post_version(FINANCE, "POST", &format!("/v1/memberships/{id}/changes"), version.into(), change).await?;
        if !said.went()? {
            eprintln!("the payer was not changed: {} {}", said.status, said.body);
        }
        said.went()
    }

    /// Gives the ones of the latest handover back. The old system learns what Harbor billed before
    /// it is switched on again.
    pub async fn give_back(&mut self) -> Result<()> {
        let (turn, _) = self.before()?.turns.last().context("nobody was handed over")?;
        self.presses_back(turn).await?.done()?;
        self.they_went_back().await
    }

    /// What follows once Harbor said yes to going back.
    pub async fn they_went_back(&mut self) -> Result<()> {
        let (turn, theirs) = self.old_mut()?.turns.pop().context("nobody was handed over")?;
        let the_move = format!("/v1/moves/{}", self.before()?.the_move);
        for n in self.with_companies(Some(&theirs)) {
            self.only_the_old_system_charges(n)?;
        }
        let mut waited = 0;
        while !list(&self.get(&the_move).await?["turns"]).iter().any(|t| t["id"] == turn && t["state"] == "back") {
            waited += 1;
            ensure!(waited < 600, "going back did not end in a minute");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for b in list(&self.get(&format!("{the_move}/turns/{turn}/billed")).await?) {
            let n = self.whose_month(b).with_context(|| format!("whose is this: {b}"))?;
            let to: NaiveDate = string(b, "/to").parse()?;
            let a = &mut self.old_mut()?.accounts[n];
            a.through = a.through.max(to);
        }
        for n in theirs {
            if let Some(a) = self.old_mut()?.accounts.get_mut(n) {
                a.on = true;
            }
        }
        Ok(())
    }

    /// What Harbor says it billed since the latest handover, for whoever runs the old system.
    pub async fn billed_by_harbor(&self) -> Result<Vec<Value>> {
        let old = self.before()?;
        let (turn, _) = old.turns.last().context("nobody was handed over")?;
        Ok(list(&self.get(&format!("/v1/moves/{}/turns/{turn}/billed", old.the_move)).await?).to_vec())
    }

    /// The member whose month a line of that list is about. A company has no number in the old system,
    /// and the story knows for whom it pays. That the list says so too has a story of its own.
    fn whose_month(&self, line: &Value) -> Result<usize> {
        match line["old_id"].as_str() {
            Some(id) => Ok(id.trim_start_matches(|c: char| !c.is_ascii_digit()).parse()?),
            None => self.told.iter().find(|t| line["payer"] == t.name.as_str()).and_then(|t| t.pays_for).context("no company has this name"),
        }
    }

    // ------------------------------------------------------------- Harbor's part

    /// Bills this month for everybody Harbor charges: a few first, then the rest.
    pub async fn harbor_run(&mut self) -> Result<String> {
        let run = self.approved_preview().await?;
        if number(&self.get(&format!("/v1/billing/runs/{run}")).await?, "/payers") == 0 {
            // Nobody is left to bill. Whether that is right, the books say.
            self.month_is_billed()?;
            return Ok(run);
        }
        self.act(&run, json!({ "action": "start", "first": 1 })).await?;
        self.go_on(&run).await?;
        Ok(run)
    }

    pub async fn approved_preview(&mut self) -> Result<String> {
        let run = self.preview().await?;
        let now = self.get(&format!("/v1/billing/runs/{run}")).await?;
        if now["needs_approval"] == true && now["approved_by"].is_null() {
            self.act_as(1, &run, json!({ "action": "approve" })).await?;
        }
        Ok(run)
    }

    /// Looks at the first few and lets the rest follow.
    pub async fn go_on(&mut self, run: &str) -> Result<()> {
        self.go_on_without_word(run).await?;
        self.deliver().await.map(drop)
    }

    /// The same, and no notice comes.
    pub async fn go_on_without_word(&mut self, run: &str) -> Result<()> {
        if self.run_in(run, &["paused", "done"]).await?["state"] == "paused" {
            self.act(run, json!({ "action": "resume" })).await?;
        }
        self.finished_without_word(run).await
    }

    /// Presses start for a run with one payer first, as Harbor wants it after a handover. Gives whether it began.
    pub async fn starts(&self, run: &str) -> Result<bool> {
        let path = format!("/v1/billing/runs/{run}");
        let version = number(&self.get(&path).await?, "/version");
        let said = self.post_version(FINANCE, "POST", &path, version, json!({ "action": "start", "first": 1 })).await?;
        if !said.went()? {
            eprintln!("the run did not begin: {} {}", said.status, said.body);
        }
        said.went()
    }

    /// Whatever staff try in Harbor for somebody the old system charges. None of it may take money.
    pub async fn harbor_tries_to_charge(&self, n: usize) -> Result<()> {
        ensure!(!self.charge(n, PRICE, None).await?.went()?, "Harbor charged Ada{n}, whom the old system charges");
        // They owe Harbor nothing, which is reason enough to refuse. Whoever means more than that is refused as well.
        let more = json!({ "more_than_owed": true, "again": true });
        let said = self.charge_also(n, PRICE, &uuid::Uuid::new_v4().to_string(), more).await?;
        ensure!(!said.went()?, "Harbor charged Ada{n}, whom the old system charges, because somebody meant more than they owe");
        let run = self.post("/v1/billing/runs", json!({ "club_id": self.club, "month": self.today()? })).await?;
        if run.went()? {
            let run = string(&run.body, "/id");
            self.run_in(&run, &["ready"]).await?;
            let version = number(&self.get(&format!("/v1/billing/runs/{run}")).await?, "/version");
            for (who, action) in [(1, "approve"), (0, "start")] {
                self.post_version(FINANCE + who, "POST", &format!("/v1/billing/runs/{run}"), version, json!({ "action": action })).await?.went()?;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Ok(())
    }

    /// What a payer owes outside Harbor's own bills, and where somebody sees it.
    pub(crate) async fn open_elsewhere(&self, n: usize, p: &mut Payer) -> Result<()> {
        let old = self.before()?;
        let open_there = old.accounts.get(n).map_or(0, |a| a.open);
        if !self.told[n].with_harbor && open_there > 0 {
            p.open_elsewhere += open_there;
            p.listed.push("the debts in the old system".into());
        }
        if self.told[n].taken_wrongly > 0 {
            p.double_on = self.shown_as_double(n).await?;
            eprintln!("{} paid the old system too, and is on {:?}", p.name, p.double_on);
        }
        for (turn, _) in &old.turns {
            for u in list(&self.get(&format!("/v1/moves/{}/turns/{turn}/unbilled", old.the_move)).await?) {
                if u["person_id"] == self.told[n].person && u["reason"].is_null() {
                    p.open_elsewhere += number(u, "/amount_minor");
                    p.listed.push("days nobody is known to have billed".into());
                }
            }
        }
        Ok(())
    }

    /// The lists that say a payer paid twice: the check of a run, payments Harbor wants looked at, and
    /// what the old system took although Harbor did, on the page Owed. That one only counts when it
    /// names Harbor's own payment and comes to what was taken.
    async fn shown_as_double(&self, n: usize) -> Result<Vec<String>> {
        let mut on = Vec::new();
        for run in list(&self.get(&format!("/v1/billing/runs?club_id={}&kind=bill", self.club)).await?).iter().filter(|r| r["state"] == "done") {
            let check = self.get(&format!("/v1/billing/runs/{}/check", string(run, "/id"))).await?;
            let about = |l: &&Value| l["account_id"] == self.account(n) && !matches!(string(l, "/reason").as_str(), "not_billed" | "not_paid" | "unknown");
            on.extend(list(&check["listed"]).iter().filter(about).map(|l| format!("the check of a run: {}", string(l, "/reason"))));
        }
        for p in self.payments(n).await?.iter().filter(|p| !p["look"].is_null()) {
            on.push(format!("a payment to look at: {}", string(p, "/look")));
        }
        let there = self.get(&format!("/v1/billing/paid-there?club_id={}", self.club)).await?;
        let both = list(&there).iter().filter(|p| p["account_id"] == self.account(n) && number(p, "/harbor_amount_minor") > 0);
        if both.map(|p| number(p, "/amount_minor")).sum::<i64>() == self.told[n].taken_wrongly {
            on.push("charged by the old system too".into());
        }
        Ok(on)
    }
}
