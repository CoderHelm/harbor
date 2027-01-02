//! Several clubs at one Harbor, each with bills, a provider and a currency of its own, and people who pay at more than
//! one. A card that the provider has stored works at every club that collects through the same account there, and for
//! nobody but its payer. The other stories know one club, so what has to hold is counted here by itself: every bill is
//! taken once, from the right card, in its own currency.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};

use crate::bank::{Back, Charge, Event, Next, State, Stored};
use crate::old::KEY as OLD_KEY;
use crate::person::{Person, Press};
use crate::world::{Account, ELSEWHERE, FINANCE, MERCHANT, Member, OTHER_KEY, OTHERS, Reply, World, list, number, shopper, string, token};

/// The first club is there already, and bills everybody a month in dollars.
pub const FIRST: usize = 0;

/// Another club, by its name and currency.
pub struct Club {
    pub name: &'static str,
    pub currency: &'static str,
    /// The account at the provider that it collects through.
    account: Account,
    key_is_good: bool,
}

impl Club {
    pub fn new(name: &'static str, currency: &'static str) -> Self {
        Self { name, currency, account: Account::First, key_is_good: true }
    }

    /// Its key opens nothing at the provider until `key_is_right`.
    pub fn with_a_wrong_key(self) -> Self {
        Self { account: Account::OtherCompany, key_is_good: false, ..self }
    }

    /// It has a key of its own, which is good, and its cards are stored there.
    pub fn with_its_own_key(self) -> Self {
        Self { account: Account::OtherCompany, key_is_good: true, ..self }
    }

    /// It collects through another account at the provider than the first club, where no card of the first is known.
    pub fn with_another_account(self) -> Self {
        Self { account: Account::OtherMerchant, ..self }
    }

    fn merchant(&self) -> &'static str {
        match self.account {
            Account::OtherMerchant => ELSEWHERE,
            Account::OtherCompany => OTHERS,
            _ => MERCHANT,
        }
    }
}

/// What the files say a month is paid with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Card {
    /// A card of this payer that is stored for this club alone.
    Own,
    /// The one that pays at the first club.
    Same,
    /// The one of the first club, at a club that collects through another account, where nobody knows it.
    UnknownThere,
    /// One for several of these clubs. The files do not say in which account it is stored, and no payment has shown it.
    ShownNowhere,
    /// The one of this other person. Harbor refuses that line and says so.
    Of(usize),
    Nothing,
}

/// A month that somebody pays at a club. The amount is in the smallest unit of the currency.
#[derive(Clone, Debug)]
pub struct Month {
    pub person: usize,
    pub club: usize,
    pub currency: &'static str,
    pub amount: i64,
    card: Card,
    /// They pay from a bank account and not with a card.
    debit: bool,
    account: String,
    shopper: String,
}

impl Month {
    pub fn new(person: usize, club: usize, currency: &'static str, amount: i64) -> Self {
        Self { person, club, currency, amount, card: Card::Own, debit: false, account: String::new(), shopper: shopper(person) }
    }

    pub fn by_debit(self) -> Self {
        Self { debit: true, ..self }
    }

    pub fn with_no_card(self) -> Self {
        Self { card: Card::Nothing, ..self }
    }

    pub fn with_the_card_of_the_first_club(self) -> Self {
        Self { card: Card::Same, ..self }
    }

    pub fn with_a_card_that_is_unknown_there(self) -> Self {
        Self { card: Card::UnknownThere, ..self }
    }

    pub fn with_a_card_shown_nowhere(self) -> Self {
        Self { card: Card::ShownNowhere, ..self }
    }

    pub fn with_the_card_of(self, person: usize) -> Self {
        Self { card: Card::Of(person), ..self }
    }

    fn has_a_card(&self) -> bool {
        matches!(self.card, Card::Own | Card::Same)
    }

    fn stored_at(&self, merchant: &str) -> Stored {
        Stored {
            merchant: merchant.into(),
            shopper: shopper(self.person),
            token: self.token(),
            method: if self.debit { "sepadirectdebit" } else { "visa" }.into(),
            last_four: format!("100{}", self.person),
        }
    }

    fn token(&self) -> String {
        match self.card {
            // The first club was there before the others, and its cards have the names they came with.
            Card::Own if self.club != FIRST => format!("{}AT{}", token(self.person), self.club),
            Card::Of(another) => token(another),
            Card::ShownNowhere => format!("{}SOMEWHERE", token(self.person)),
            Card::Own | Card::Same | Card::UnknownThere | Card::Nothing => token(self.person),
        }
    }
}

/// A charge as the provider has it.
#[derive(Debug)]
struct Charged {
    psp: String,
    amount: i64,
    state: State,
    shopper: String,
    at: DateTime<Utc>,
}

/// Whom Harbor asks after a refusal on the same day is a fault only when it could know of that refusal.
const AT_ONCE: TimeDelta = TimeDelta::seconds(20);

pub struct Places {
    pub w: World,
    clubs: Vec<String>,
    accounts_there: Vec<String>,
    /// Harbor's number for the account of the first club whose key is wrong.
    waits_for_its_key: Option<String>,
    pub months: Vec<Month>,
}

fn written(minor: i64, currency: &str) -> String {
    if currency == "JPY" { minor.to_string() } else { format!("{}.{:02}", minor / 100, minor % 100) }
}

impl Places {
    /// Everybody has a card and a membership at the first club, and these other clubs and memberships.
    pub async fn open(people: usize, others: &[Club], more: Vec<Month>) -> Result<Self> {
        Self::open_in(World::open(vec![Member::card(); people]).await?, people, others, more).await
    }

    /// The same with every card at Stripe.
    pub async fn open_with_stripe(people: usize, others: &[Club], more: Vec<Month>) -> Result<Self> {
        Self::open_in(World::open_with_stripe(vec![Member::card(); people]).await?, people, others, more).await
    }

    async fn open_in(w: World, people: usize, others: &[Club], more: Vec<Month>) -> Result<Self> {
        let at = if w.is_at_stripe() { "stripe" } else { "adyen" };
        let mut files = w.own_files();
        for (name, text) in &mut files {
            for (n, c) in others.iter().enumerate() {
                match *name {
                    "clubs.csv" => *text += &format!("C{},{},America/New_York,{},US\n", n + 2, c.name, c.currency),
                    "payment_methods.csv" => {
                        for m in more.iter().filter(|m| m.club == n + 1 && m.card != Card::Nothing) {
                            let (p, merchant) = (m.person, if m.card == Card::ShownNowhere { "" } else { c.merchant() });
                            let kind = if m.debit { "bank" } else { "card" };
                            *text += &format!("T{p}-{n},P{p},C{},{at},{},{},{kind},Ending 100{p},100{p},true,{merchant}\n", n + 2, m.token(), shopper(p));
                        }
                    }
                    _ => {}
                }
            }
            for (n, m) in more.iter().enumerate() {
                match *name {
                    "memberships.csv" => {
                        let price = written(m.amount, m.currency);
                        *text += &format!("X{n},L1,C{},P{},active,2030-08-01,2031-02-28,{price},{}\n", m.club + 1, m.person, m.currency);
                    }
                    "membership_people.csv" => *text += &format!("XP{n},X{n},P{}\n", m.person),
                    _ => {}
                }
            }
        }
        // The other company is not there yet, so its key opens nothing and its cards come with it.
        if others.iter().any(|c| !c.key_is_good) {
            w.bank(Event::KeyIsWrong(OTHER_KEY.into())).await?;
        } else if others.iter().any(|c| c.merchant() == OTHERS) {
            w.bank(Event::Company { key: OTHER_KEY.into(), merchant: OTHERS.into() }).await?;
        }
        for m in more.iter().filter(|m| m.club != FIRST && m.card == Card::Own) {
            let c = &others[m.club - 1];
            if c.key_is_good {
                w.bank(Event::Store(m.stored_at(c.merchant()))).await?;
            }
        }
        for m in more.iter().filter(|m| m.card == Card::ShownNowhere) {
            w.bank(Event::Store(m.stored_at(MERCHANT))).await?;
        }
        // The first club is charged by Harbor already, so a person has to agree to each new membership there.
        let path = w.sends_files(FINANCE, files).await.context("bringing the other clubs in")?;
        w.answers(FINANCE, &path, false).await?;
        // One that bills in another currency than its club has to be meant so.
        let other = more.iter().any(|m| m.club == FIRST && m.currency != "USD" || m.club != FIRST && m.currency != others[m.club - 1].currency);
        let began = if other { w.presses_load_with_its_currencies(FINANCE, &path).await? } else { w.presses_load(FINANCE, &path).await? };
        ensure!(began, "the files of the other clubs were not loaded");
        w.is_loaded(FINANCE, &path).await?;
        for (n, month) in more.iter().enumerate() {
            let (there,): (bool,) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM platform.import_record r JOIN memberships.membership m ON m.id = r.target_id WHERE r.file = 'memberships' AND r.source_key = $1)",
            )
            .bind(format!("X{n}"))
            .fetch_one(&w.pool)
            .await?;
            ensure!(there, "{month:?} did not come in, so this story shows nothing: {}", w.get(&format!("{path}/problems")).await?);
        }
        // A card that did not come in would look like a club that does not charge.
        let problems = w.get(&format!("{path}/problems?file=payment_methods")).await?;
        for m in more.iter().filter(|m| m.club != FIRST && m.card != Card::Nothing) {
            let line = format!("T{}-{}", m.person, m.club - 1);
            let refused = list(&problems).iter().find(|p| p["old_id"] == line && p["severity"] == "refused");
            ensure!(
                refused.is_some() == matches!(m.card, Card::UnknownThere | Card::Of(_)),
                "a card is good for its payer at every club of this account, and for nobody else: {line} of {m:?} in {problems}"
            );
            if let Some(p) = refused {
                println!("refused: line {line} of payment_methods.csv, {}", string(p, "/message"));
            }
            if m.card == Card::UnknownThere {
                let why = refused.map(|p| string(p, "/message").to_lowercase()).unwrap_or_default();
                ensure!(why.contains("card") && why.contains("club"), "the reason does not say that a card is needed at that club: {why:?}");
            }
        }
        sqlx::query("DELETE FROM platform.run_by").execute(&w.pool).await.context("making the clubs Harbor's own")?;

        let mut p = Self { clubs: vec![w.club.clone()], accounts_there: vec![w.provider_account.clone()], waits_for_its_key: None, months: Vec::new(), w };
        for c in others {
            let (id,): (String,) = sqlx::query_as("SELECT id::text FROM platform.club WHERE name = $1").bind(c.name).fetch_one(&p.w.pool).await?;
            let part = p.w.provider_part_at(c.account);
            let set = p.w.post_as(FINANCE, &format!("/v1/clubs/{id}/billing"), part).await?.done()?;
            let on = list(&set["providers"]).iter().find(|a| a["state"] == "on").map(|a| string(a, "/id"));
            let on = on.context("no provider is on")?;
            if c.key_is_good && c.merchant() != MERCHANT {
                p.w.own_address.push((c.merchant().into(), on.clone()));
            }
            if !c.key_is_good {
                p.waits_for_its_key.get_or_insert_with(|| on.clone());
            }
            p.accounts_there.push(on);
            p.clubs.push(id);
        }
        let first = (0..people).map(|n| Month::new(n, FIRST, "USD", crate::world::PRICE));
        for mut m in first.chain(more).collect::<Vec<_>>() {
            let found: (String,) = sqlx::query_as(
                "SELECT a.id::text FROM billing.account a JOIN people.person p ON p.id = a.person_id WHERE p.first_name = $1 AND a.club_id = $2::uuid AND a.currency = $3",
            )
            .bind(format!("Ada{}", m.person))
            .bind(&p.clubs[m.club])
            .bind(m.currency)
            .fetch_one(&p.w.pool)
            .await
            .with_context(|| format!("there is no account for {m:?}"))?;
            m.account = found.0;
            p.months.push(m);
        }
        Ok(p)
    }

    /// Somebody types their card into the page for a month that no card came with.
    pub async fn card_for(&mut self, month: usize) -> Result<()> {
        let (account, n) = (self.months[month].account.clone(), self.months[month].person);
        self.w.open_page(&account, "card").await?;
        self.w.bank(Event::StoredOnPage { token: format!("PAGE{month}"), method: "visa".into(), last_four: format!("300{n}") }).await?;
        self.w.deliver().await?;
        let now = self.w.get(&format!("/v1/billing/accounts/{account}")).await?;
        ensure!(now["way_to_pay"] == "chosen", "the card they typed in is not what pays: {now}");
        // Harbor calls a payer who has no name at the provider yet by its own number.
        self.months[month].shopper = account;
        self.months[month].card = Card::Own;
        Ok(())
    }

    /// Works the month of a club out. Where somebody else has to approve that, they do.
    pub async fn preview(&self, club: usize) -> Result<String> {
        let what = json!({ "club_id": self.clubs[club], "month": self.w.today()? });
        let run = string(&self.w.post("/v1/billing/runs", what).await?.done()?, "/id");
        let now = self.w.run_in(&run, &["ready"]).await?;
        // The first one after another system had the club.
        if now["needs_approval"] == true && now["approved_by"].is_null() {
            self.w.act_as(1, &run, json!({ "action": "approve" })).await?;
        }
        Ok(run)
    }

    /// Harbor's own number for a club.
    pub fn number_of(&self, club: usize) -> &str {
        &self.clubs[club]
    }

    pub async fn sells_the_plan(&self, club: usize, currency: &str) -> Result<()> {
        self.w.is_for_sale_at(&self.clubs[club], currency).await
    }

    /// A member of the first club belongs to another club from a day on, at the same price. Gives their account there.
    pub async fn moves_to(&self, person: usize, club: usize, on: &str) -> Result<String> {
        self.w.changes(person, json!({ "kind": "transfer_club", "club_id": self.clubs[club], "price_minor": crate::world::PRICE, "on": on })).await?;
        let sql = "SELECT there.id::text FROM billing.account here JOIN billing.account there ON there.person_id = here.person_id WHERE here.id = $1::uuid AND there.club_id = $2::uuid";
        Ok(sqlx::query_scalar(sql).bind(self.w.account(person)).bind(&self.clubs[club]).fetch_one(&self.w.pool).await?)
    }

    /// Starts the runs of all clubs in the same moment.
    pub async fn all_start(&self, runs: &[String]) -> Result<()> {
        let start = |run: &String| {
            let run = run.clone();
            async move { self.w.act(&run, json!({ "action": "start" })).await }
        };
        futures(runs.iter().map(start).collect()).await
    }

    /// Bills the month of one club, up to the end. The first run after another system had the club begins with a small
    /// group, and goes on once somebody looked at it.
    pub async fn bills(&self, club: usize) -> Result<String> {
        let run = self.preview(club).await?;
        let (small,): (bool,) = sqlx::query_as("SELECT billing.first_run_due($1::uuid)").bind(&self.clubs[club]).fetch_one(&self.w.pool).await?;
        if small {
            ensure!(self.w.starts(&run).await?, "a small group could not be billed first");
            if self.w.run_in(&run, &["paused", "done"]).await?["state"] == "paused" {
                self.w.act(&run, json!({ "action": "resume" })).await?;
            }
        } else {
            self.w.act(&run, json!({ "action": "start" })).await?;
        }
        self.finish(std::slice::from_ref(&run)).await?;
        Ok(run)
    }

    /// Waits until these runs have asked for all they can. Two minutes are far more than they need.
    pub async fn finish(&self, runs: &[String]) -> Result<()> {
        for _ in 0..1200 {
            let (left,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM billing.run_item i LEFT JOIN billing.payment p ON p.run_item_id = i.id
                 WHERE i.run_id = ANY($1::uuid[]) AND (i.state IN ('new', 'invoiced') OR p.state = 'sent')",
            )
            .bind(runs)
            .fetch_one(&self.w.pool)
            .await?;
            if left == 0 {
                return self.w.deliver().await.map(drop);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("a run waits for ever: {}", self.runs(runs).await?)
    }

    /// Presses Start, and again once whatever stopped it is over. Harbor may refuse a start that cannot take anything.
    pub async fn goes_on(&self, run: &str) -> Result<()> {
        let path = format!("/v1/billing/runs/{run}");
        let now = self.w.get(&path).await?;
        let action = match string(&now, "/state").as_str() {
            "ready" => "start",
            "paused" => "resume",
            _ => return Ok(()),
        };
        let said = self.w.post_version(FINANCE, "POST", &path, number(&now, "/version"), json!({ "action": action })).await?;
        if !said.went()? {
            eprintln!("the run could not {action}: {}", said.body["detail"]);
        }
        Ok(())
    }

    /// The fault lies with the club, so none of its members is a debtor for it: nobody owes since a refusal, is written
    /// to, or is kept out at the door, and no try of theirs is used up.
    pub async fn no_member_hears_of_it(&self, club: usize) -> Result<()> {
        let told: Vec<(String, i64)> = sqlx::query_as(
            "SELECT e.type, count(*) FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id
             WHERE a.club_id = $1::uuid AND e.type IN ('debt.opened', 'debt.message_due', 'debt.needs_a_person', 'account.blocked') GROUP BY e.type ORDER BY e.type",
        )
        .bind(&self.clubs[club])
        .fetch_all(&self.w.pool)
        .await?;
        let (counted,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM billing.payment_failure f JOIN billing.account a ON a.id = f.account_id
             WHERE a.club_id = $1::uuid AND f.lifted_at IS NULL AND f.next <> 'nobodys_fault'",
        )
        .bind(&self.clubs[club])
        .fetch_one(&self.w.pool)
        .await?;
        ensure!(told.is_empty() && counted == 0, "THE MEMBERS PAY FOR A FAULT OF THE CLUB: {told:?}, and {counted} tries of theirs were counted");
        Ok(())
    }

    /// No request to charge at these clubs comes to an answer, or all do again.
    pub async fn requests_wait(&self, on: bool) -> Result<()> {
        for m in self.months.iter().filter(|m| m.club != FIRST) {
            self.w.bank(Event::ChargesWait { token: m.token(), on }).await?;
        }
        Ok(())
    }

    pub async fn until_each_was_sent(&self) -> Result<()> {
        for _ in 0..600 {
            let there: BTreeMap<String, u32> = self.w.http.get(format!("{}/bank/door", self.w.provider.url)).send().await?.json().await?;
            if self.months.iter().filter(|m| m.club != FIRST).all(|m| there.get(&m.token()).is_some_and(|came| *came > 0)) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("not every club asked the provider, so this story shows nothing")
    }

    fn again(&self, club: usize, runs: &[String]) -> Press {
        Press::new(format!("/v1/clubs/{}/billing/works-again", self.clubs[club]), json!({ "runs": runs }))
    }

    /// Somebody says that the provider accepts the key of this club again, and lets these runs go on.
    pub async fn works_again(&self, who: &Person, club: usize, runs: &[String]) -> Result<Reply> {
        self.w.press(who, &self.again(club, runs)).await
    }

    pub async fn no_key_says_that_it_works(&self, key: &str, club: usize, runs: &[String]) -> Result<()> {
        let said = self.w.press_with_key(key, &self.again(club, runs)).await?;
        ensure!(said.status == 403, "a key said that the provider accepts a club again: {} {}", said.status, said.body);
        Ok(())
    }

    /// Harbor offers to let these runs go on and no others, with what they are to take.
    pub async fn only_these_go_on(&self, club: usize, runs: &[String], sum: i64) -> Result<()> {
        let offered = self.w.get(&format!("/v1/clubs/{}/billing/works-again", self.clubs[club])).await?;
        let mut there: Vec<String> = list(&offered["runs"]).iter().map(|r| string(r, "/run_id")).collect();
        let mut wanted = runs.to_vec();
        there.sort();
        wanted.sort();
        ensure!(there == wanted, "these are to go on: {wanted:?}, and Harbor offers {offered}");
        ensure!(offered["sums"] == json!([{ "currency": "USD", "amount_minor": sum }]), "they are to take {sum}, and Harbor says {offered}");
        ensure!(number(&offered, "/payers") == runs.len() as i64, "one payer waits in each of them, and Harbor says {offered}");
        Ok(())
    }

    /// How many lines in Activity say that a run went on.
    pub async fn times_resumed(&self, run: &str) -> Result<i64> {
        let sql = "SELECT count(*) FROM platform.audit_log WHERE action = 'billing_run.resumed' AND subject_id = $1::uuid";
        Ok(sqlx::query_scalar(sql).bind(run).fetch_one(&self.w.pool).await?)
    }

    pub async fn runs(&self, runs: &[String]) -> Result<Value> {
        let mut out = Vec::new();
        for run in runs {
            out.push(self.w.get(&format!("/v1/billing/runs/{run}")).await?);
        }
        Ok(out.into())
    }

    /// The key of the club with the wrong one opens an account at last, in which the cards are known.
    pub async fn key_is_right(&mut self) -> Result<()> {
        self.w.bank(Event::Company { key: OTHER_KEY.into(), merchant: OTHERS.into() }).await?;
        // What that account has to say arrives at a club that uses it, and all clubs with its key hear it there.
        let there = self.waits_for_its_key.take().context("no club waits for its key")?;
        self.w.own_address.push((OTHERS.into(), there));
        for m in self.months.iter().filter(|m| m.club != FIRST) {
            self.w.bank(Event::Store(m.stored_at(OTHERS))).await?;
        }
        Ok(())
    }

    /// The first payment of a month, by Harbor's number.
    pub async fn payment_of(&self, month: usize) -> Result<Value> {
        let page = self.w.get(&format!("/v1/payments?account_id={}&limit=200", self.months[month].account)).await?;
        list(&page["payments"]).last().cloned().with_context(|| format!("nothing was asked for {:?}", self.months[month]))
    }

    /// Harbor's numbers for the first payments of these months.
    pub async fn payments_of(&self, months: [usize; 2]) -> Result<Vec<String>> {
        let mut all = Vec::new();
        for month in months {
            all.push(string(&self.payment_of(month).await?, "/id"));
        }
        Ok(all)
    }

    /// Every month of these clubs was taken once, in full and in its currency, and nothing else was taken from anybody.
    /// Whoever is with another club was asked for nothing, and is on no list as somebody whose card was refused.
    pub async fn each_was_taken_once(&self, clubs: &[usize]) -> Result<()> {
        let book = self.w.book().await?;
        ensure!(book.misuse.is_empty(), "the provider was asked for what nobody may ask: {:?}", book.misuse);
        ensure!(book.not_held.is_empty(), "a card was to be charged through an account that does not know it: {:?}", book.not_held);
        let mut whose: BTreeMap<String, Vec<(i64, String, State, String)>> = BTreeMap::new();
        for c in &book.charges {
            let payment = self.w.get(&format!("/v1/payments/{}", c.reference)).await.context("the provider has a charge that Harbor does not know")?;
            let harbor_says = (number(&payment, "/taken_minor"), string(&payment, "/currency"));
            ensure!(harbor_says == (c.amount, c.currency.clone()), "Harbor says {harbor_says:?} was taken, and the provider says {c:?}");
            whose.entry(string(&payment, "/account_id")).or_default().push((c.amount, c.currency.clone(), c.state, c.shopper.clone()));
        }
        for m in &self.months {
            let taken = whose.remove(&m.account).unwrap_or_default();
            let account = self.w.get(&format!("/v1/billing/accounts/{}", m.account)).await?;
            ensure!(account["currency"] == m.currency, "a bill in {} is kept in another currency: {account}", m.currency);
            if clubs.contains(&m.club) && !m.has_a_card() {
                ensure!(taken.is_empty(), "{m:?} has no card there, and this was taken: {taken:?}");
                ensure!(number(&account, "/owes_minor") == m.amount, "{m:?} was billed and not paid, and Harbor says they owe something else: {account}");
                self.waits_for_a_person(m).await?;
            } else if clubs.contains(&m.club) {
                let once = [(m.amount, m.currency.to_string(), State::Taken, m.shopper.clone())];
                if taken != once {
                    bail!("NOT TAKEN ONCE: {m:?} is {taken:?} at the provider. {}", self.what_stands_at(m).await?);
                }
                ensure!(number(&account, "/owes_minor") == 0, "{m:?} was paid, and Harbor says they owe something: {account}");
            } else {
                ensure!(taken.is_empty(), "{m:?} was taken by a club that has no key: {taken:?}");
                let owed = self.w.get(&format!("/v1/billing/failures?club_id={}&held=true", self.clubs[m.club])).await?;
                ensure!(list(&owed).is_empty(), "somebody counts as refused, and it was the key of the club: {owed}");
            }
        }
        ensure!(whose.is_empty(), "money was taken from accounts that owe nothing: {whose:?}");
        Ok(())
    }

    /// What Harbor ever asked of the provider for the account of a month, whatever became of it.
    async fn asked_for(&self, m: &Month) -> Result<Vec<Charged>> {
        let mut all = Vec::new();
        for c in self.w.book().await?.charges.into_iter().filter(|c| c.asked_by != OLD_KEY) {
            let payment = self.w.get(&format!("/v1/payments/{}", c.reference)).await.context("the provider has a charge that Harbor does not know")?;
            if payment["account_id"] == m.account {
                all.push(Charged { psp: c.psp, amount: c.amount, state: c.state, shopper: c.shopper, at: c.at });
            }
        }
        Ok(all)
    }

    /// The bank refuses the card of a month so many times, for lack of money.
    pub async fn is_refused(&self, month: usize, times: usize) -> Result<()> {
        self.w.bank(Event::Next { token: self.months[month].token(), what: vec![Next::Refuse("12".into()); times] }).await
    }

    /// How often the card of these months was asked for, and how many of those were refused.
    pub async fn asked_and_refused(&self, months: &[usize]) -> Result<(usize, usize)> {
        let mut all = Vec::new();
        for month in months {
            all.extend(self.asked_for(&self.months[*month]).await?);
        }
        Ok((all.len(), all.iter().filter(|c| c.state == State::Refused).count()))
    }

    /// Nobody in person asked for any of these. No club took its card twice on one day, and once the card was refused
    /// anywhere, no club asked for it again on that day. What was sent before anybody could know of the refusal is none.
    pub async fn a_refusal_ends_the_day(&self, months: &[usize]) -> Result<()> {
        let mut all = Vec::new();
        for month in months {
            all.extend(self.asked_for(&self.months[*month]).await?.into_iter().map(|c| (*month, c)));
        }
        all.sort_by_key(|(_, c)| c.at);
        for (n, (month, first)) in all.iter().enumerate() {
            for (other, later) in all[n + 1..].iter().filter(|(_, c)| c.at.date_naive() == first.at.date_naive()) {
                ensure!(month != other, "TWICE IN A DAY: one club asked for the same card at {} and at {}", first.at, later.at);
                let known = first.state == State::Refused && later.at - first.at > AT_ONCE;
                ensure!(!known, "REFUSED TODAY, AND ASKED AGAIN: {first:?} for {:?}, and then {later:?}", self.months[*month]);
            }
        }
        Ok(())
    }

    /// Bills a month at the second club, which collects through an account of its own at the provider. All that is taken for it has
    /// to arrive in that account, and to be this much. Money in the account of the first club is with the wrong one.
    pub async fn is_paid_to_the_second(&self, amount: i64) -> Result<()> {
        let before = self.w.book().await?.charges.len();
        self.bills(1).await?;
        let book = self.w.book().await?;
        let new = &book.charges[before..];
        let astray: Vec<_> = new.iter().filter(|c| c.merchant != ELSEWHERE).collect();
        ensure!(astray.is_empty(), "THE MONEY REACHED THE WRONG CLUB: the second club billed this, and it went to the account of the first: {astray:?}");
        ensure!(book.not_held.is_empty(), "a card was to be charged through an account that does not know it: {:?}", book.not_held);
        let taken: i64 = new.iter().filter(|c| c.state == State::Taken).map(|c| c.amount).sum();
        ensure!(taken == amount, "the second club has {amount} to get from cards, and {taken} was taken: {new:?}");
        Ok(())
    }

    /// The one bill of the second club with the part of another payer on it, by itself or beside what they owe there for their own.
    /// Gives the bill, its account and its sum.
    pub async fn bill_of_the_second(&self, person: usize, part: i64, own: i64) -> Result<(String, String, i64)> {
        let sql = "SELECT i.id::text, i.account_id::text, i.total_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id
             WHERE i.club_id = $1::uuid AND a.person_id = $2::uuid AND i.kind = 'invoice' AND i.total_minor IN ($3, $3 + $4)";
        let found: Vec<(String, String, i64)> =
            sqlx::query_as(sql).bind(&self.clubs[1]).bind(&self.w.told[person].person).bind(part).bind(own).fetch_all(&self.w.pool).await?;
        let [one] = found.as_slice() else { bail!("the second club makes one bill with {part} on it for person {person}, and there are {found:?}") };
        Ok(one.clone())
    }

    /// How often a card of somebody was asked through the account of the first club, whether the bank said yes or no.
    pub async fn asked_at_the_first(&self, person: usize) -> Result<usize> {
        let whose = self.w.shopper(person);
        Ok(self.w.book().await?.charges.iter().filter(|c| c.shopper == whose && c.merchant != ELSEWHERE).count())
    }

    /// All that was ever asked for one bill, or put on it later, came through the account of the second club. Gives what of it paid the bill.
    pub async fn taken_for_the_second(&self, bill: &str) -> Result<i64> {
        let sql = "SELECT p.id::text, coalesce(sum(s.amount_minor), 0)::bigint FROM billing.payment p
             LEFT JOIN billing.settlement s ON s.source_id = p.id AND s.invoice_id = $1::uuid
             WHERE p.invoice_id = $1::uuid OR s.invoice_id IS NOT NULL GROUP BY p.id";
        let paid: HashMap<String, i64> = sqlx::query_as(sql).bind(bill).fetch_all(&self.w.pool).await?.into_iter().collect();
        let book = self.w.book().await?;
        ensure!(book.not_held.is_empty(), "THE WRONG CLUB ASKED: a card was to be charged through an account that does not know it: {:?}", book.not_held);
        let charges: Vec<_> = book.charges.iter().filter(|c| paid.contains_key(&c.reference)).collect();
        let astray: Vec<_> = charges.iter().filter(|c| c.merchant != ELSEWHERE).collect();
        ensure!(astray.is_empty(), "THE MONEY REACHED THE WRONG CLUB: the second club billed this, and it went to the account of the first: {astray:?}");
        let taken: Vec<_> = charges.iter().filter(|c| c.state == State::Taken).collect();
        ensure!(taken.len() < 2, "ONE BILL, AND {} CHARGES: {taken:?}", taken.len());
        Ok(taken.iter().map(|c| paid[&c.reference]).sum())
    }

    /// What the clubs have billed for the membership that a member began with, by club and payer, over all months.
    pub async fn billed_for(&self, member: usize) -> Result<BTreeMap<(usize, String), i64>> {
        let sql = "SELECT i.club_id::text, coalesce(p.first_name, c.name), sum(l.net_minor + l.tax_minor)::bigint
             FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id JOIN billing.account a ON a.id = i.account_id
             JOIN platform.import_record r ON r.target_id = l.membership_id AND r.file = 'memberships' AND r.source_key = $1
             LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id
             WHERE i.kind = 'invoice' GROUP BY 1, 2";
        let rows: Vec<(String, String, i64)> = sqlx::query_as(sql).bind(format!("M{member}")).fetch_all(&self.w.pool).await?;
        rows.into_iter()
            .map(|(club, payer, minor)| Ok(((self.clubs.iter().position(|c| *c == club).context("a bill of no club here")?, payer), minor)))
            .collect()
    }

    /// For each of the two clubs, what its bills got from cards is in its own account at the provider, to the cent. Each bill
    /// stands on an account of the club that made it.
    pub async fn each_club_has_its_own_money(&self) -> Result<()> {
        let (elsewhere,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.club_id <> i.club_id")
                .fetch_one(&self.w.pool)
                .await?;
        ensure!(elsewhere == 0, "ON THE WRONG ACCOUNT: {elsewhere} bills of one club stand on an account of the other");
        let charges = self.w.book().await?.charges;
        for (club, merchant) in self.clubs.iter().zip([MERCHANT, ELSEWHERE]) {
            let sql = "SELECT coalesce(sum(s.amount_minor), 0)::bigint FROM billing.settlement s JOIN billing.invoice i ON i.id = s.invoice_id
                 WHERE s.kind = 'payment' AND i.club_id = $1::uuid";
            let paid: i64 = sqlx::query_scalar(sql).bind(club).fetch_one(&self.w.pool).await?;
            let taken: i64 = charges.iter().filter(|c| c.merchant == merchant && c.state == State::Taken).map(|c| c.amount).sum();
            ensure!(paid == taken, "THE MONEY REACHED THE WRONG CLUB: bills of {merchant} over {paid} are paid, and its account at the provider got {taken}");
        }
        Ok(())
    }

    /// What is open on the bills that a club made for a payer.
    pub async fn is_open_at(&self, club: usize, payer: &str) -> Result<i64> {
        let sql = "SELECT coalesce(sum(i.open_minor), 0)::bigint FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id
             LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id
             WHERE i.club_id = $1::uuid AND a.club_id = i.club_id AND coalesce(p.first_name, c.name) = $2";
        Ok(sqlx::query_scalar(sql).bind(&self.clubs[club]).bind(payer).fetch_one(&self.w.pool).await?)
    }

    /// Another system still charges both clubs. Its files say that the first member pays a part of what the second has, and that
    /// the second is at the first club or already at the other.
    pub async fn files_of_the_other_system(&self, second_club: &Club, part: i64, moved: bool) -> Result<()> {
        sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), id, 'payments', 'there' FROM platform.club ON CONFLICT DO NOTHING")
            .execute(&self.w.pool)
            .await
            .context("giving the clubs back to the system from before")?;
        self.w.bring(self.files_with_a_part(second_club, part, moved)?).await?;
        let sql = "SELECT m.club_id::text, (SELECT count(*) FROM billing.split s WHERE s.membership_id = m.id AND s.amount_minor = $1)
             FROM memberships.membership m JOIN platform.import_record r ON r.target_id = m.id WHERE r.file = 'memberships' AND r.source_key = 'M1'";
        let (club, parts): (String, i64) = sqlx::query_as(sql).bind(part).fetch_one(&self.w.pool).await?;
        ensure!((club == self.clubs[usize::from(moved)], parts) == (true, 1), "the files were not loaded as they say: club {club}, and {parts} parts");
        Ok(())
    }

    /// The files of both clubs, with the part the first member pays of what the second has.
    pub fn files_with_a_part(&self, second_club: &Club, part: i64, moved: bool) -> Result<Vec<(&'static str, String)>> {
        let mut files = self.w.own_files();
        for (name, text) in &mut files {
            match *name {
                "clubs.csv" => *text += &format!("C2,{},America/New_York,{},US\n", second_club.name, second_club.currency),
                "memberships.csv" if moved => {
                    ensure!(text.contains("\nM1,L1,C1,"), "the files have no second member: {text}");
                    *text = text.replace("\nM1,L1,C1,", "\nM1,L1,C2,");
                }
                _ => {}
            }
        }
        files.push((
            "membership_payers.csv",
            format!("id,membership_id,person_id,pays,amount,currency\nS1,M1,P0,amount,{},USD\nS2,M1,P1,rest,,\n", written(part, "USD")),
        ));
        Ok(files)
    }

    /// From now on Harbor charges both clubs.
    pub async fn harbor_charges_both(&self) -> Result<()> {
        sqlx::query("DELETE FROM platform.run_by").execute(&self.w.pool).await.context("making the clubs Harbor's own").map(drop)
    }

    /// Somebody at the desk charges the stored card for one bill, on the account it stands on.
    pub async fn staff_charge_a_bill(&self, (bill, account, amount): &(String, String, i64)) -> Result<Reply> {
        let what = json!({ "account_id": account, "amount_minor": amount, "how": "stored", "invoice_id": bill });
        let said = self.w.post_as(FINANCE, "/v1/payments", what).await?;
        self.w.deliver().await?;
        Ok(said)
    }

    /// How much each club lists as owed by whoever has an account there, the first club first.
    pub async fn is_listed_as_owing(&self, person: usize) -> Result<Vec<i64>> {
        let mut owed = Vec::new();
        for club in &self.clubs {
            let debts = self.w.get(&format!("/v1/billing/debts?club_id={club}&limit=200")).await?;
            let theirs = list(&debts["debts"]).iter().filter(|d| d["person_id"] == self.w.told[person].person.as_str());
            owed.push(theirs.map(|d| number(d, "/open_minor")).sum());
        }
        Ok(owed)
    }

    /// Somebody at the desk charges what is owed for a month. Gives whether Harbor let them.
    pub async fn staff_charge(&self, month: usize) -> Result<bool> {
        let m = &self.months[month];
        let what = json!({ "account_id": m.account, "amount_minor": m.amount, "how": "stored" });
        let went = self.w.post_as(FINANCE, "/v1/payments", what).await?.went()?;
        self.w.deliver().await?;
        Ok(went)
    }

    /// Another system ran all these clubs until the end of February, and Harbor has charged for them since.
    pub async fn another_system_was_here(&self) -> Result<()> {
        sqlx::query(
            "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from)
             SELECT gen_random_uuid(), c.id, 'payments', 'here', timestamp '2031-03-01' AT TIME ZONE c.time_zone FROM platform.club c WHERE c.id = ANY($1::uuid[])",
        )
        .bind(&self.clubs)
        .execute(&self.w.pool)
        .await
        .context("noting since when Harbor charges")?;
        Ok(())
    }

    /// That system takes a month from the card of somebody all the same, and Harbor hears of it by a notice.
    pub async fn is_taken_by_the_other_system(&self, month: usize) -> Result<()> {
        let m = &self.months[month];
        let body = json!({
            "merchantAccount": MERCHANT, "amount": { "value": m.amount, "currency": m.currency }, "reference": "OLD-203103", "shopperReference": m.shopper,
            "paymentMethod": { "storedPaymentMethodId": m.token() }, "shopperInteraction": "ContAuth", "recurringProcessingModel": "Subscription",
        });
        self.w.asks_as_the_other_system("OLD-203103", &body).await?;
        self.w.deliver().await.map(drop)
    }

    /// The one entry about what the other system took, on the list that is not of one club.
    pub async fn one_waits_for_a_word(&self) -> Result<String> {
        let there = self.w.get("/v1/billing/paid-there").await?;
        let [one] = list(&there) else { bail!("ONE PAYMENT, AND NOT ONE ENTRY: the list of what the other system took is {there}") };
        Ok(string(one, "/id"))
    }

    pub async fn nothing_waits_for_a_word(&self) -> Result<()> {
        let there = self.w.get("/v1/billing/paid-there").await?;
        ensure!(list(&there).is_empty(), "somebody said what that payment was for, and it is still on the list: {there}");
        Ok(())
    }

    /// Somebody at the desk says that this payment was for March at the club of a month.
    pub async fn it_was_for(&self, old_payment: &str, month: usize) -> Result<()> {
        let (membership,): (String,) = sqlx::query_as("SELECT id::text FROM memberships.membership WHERE account_id = $1::uuid")
            .bind(&self.months[month].account)
            .fetch_one(&self.w.pool)
            .await?;
        let days = json!([{ "membership_id": membership, "from": "2031-03-01", "to": "2031-03-31" }]);
        let what = json!({ "days": days, "reason": "The report of the other system names the club" });
        self.w.post_as(FINANCE, &format!("/v1/old-payments/{old_payment}/what-for"), what).await?.done().map(drop)
    }

    /// The payer of a month tells their bank that they never made this payment, and Harbor hears of it.
    pub async fn is_disputed(&self, month: usize) -> Result<()> {
        let asked = self.asked_for(&self.months[month]).await?;
        let [paid] = asked.as_slice() else { bail!("one payment was to be disputed, and there are {asked:?}") };
        let reason = if self.w.is_at_stripe() { "fraudulent" } else { "10.4 Other fraud" };
        self.w.bank(Event::Chargeback { payment: paid.psp.clone(), reason: reason.into() }).await?;
        self.w.deliver().await?;
        let open = self.w.get(&format!("/v1/payments/{}", string(&self.payment_of(month).await?, "/id"))).await?;
        ensure!(list(&open["disputes"]).iter().any(|d| d["state"] == "open"), "the bank said that it is disputed, and Harbor does not show it: {open}");
        Ok(())
    }

    /// The payments of two months from one card are disputed so closely that both notices have to wait for the same
    /// account, which this story holds: the one of the two that is held last. The first notice is about just that one.
    /// Whoever takes the accounts of a card in one order lets the second notice wait behind the first. Whoever begins
    /// with the account that a notice is about makes each wait for what the other has, every time.
    pub async fn are_disputed_across(&self, months: [usize; 2]) -> Result<()> {
        let account = |month: usize| self.months[month].account.clone();
        let [first, last] = if account(months[0]) < account(months[1]) { months } else { [months[1], months[0]] };
        let before = self.waited_for_each_other().await?;
        let mut held = self.w.pool.begin().await?;
        sqlx::query("SELECT 1 FROM billing.account WHERE id = $1::uuid FOR UPDATE").bind(account(last)).execute(&mut *held).await?;
        let to_them = async {
            self.w.bank(Event::Chargeback { payment: self.only_payment(last).await?, reason: "10.4 Other fraud".into() }).await?;
            let one = async { self.w.deliver().await };
            let other = async {
                self.so_many_wait(1).await?;
                self.w.bank(Event::Chargeback { payment: self.only_payment(first).await?, reason: "10.4 Other fraud".into() }).await?;
                let sent = async { self.w.deliver().await };
                let let_go = async {
                    self.so_many_wait(2).await?;
                    held.commit().await.context("letting the account go")
                };
                let (sent, ()) = tokio::try_join!(sent, let_go)?;
                Ok::<_, anyhow::Error>(sent)
            };
            tokio::try_join!(one, other)
        };
        let (one, other) = to_them.await?;
        ensure!(one.iter().chain(&other).all(|s| (200..300).contains(&s.status)), "Harbor did not take every notice: {one:?} {other:?}");
        // The database says so a moment later.
        for _ in 0..30 {
            ensure!(self.waited_for_each_other().await? == before, "TWO CLUBS WAITED FOR EACH OTHER: the accounts of one card are not held in one order");
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Ok(())
    }

    async fn waited_for_each_other(&self) -> Result<i64> {
        let sql = "SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()";
        Ok(sqlx::query_scalar(sql).fetch_one(&self.w.pool).await?)
    }

    async fn so_many_wait(&self, n: i64) -> Result<()> {
        let sql = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
        for _ in 0..200 {
            if sqlx::query_scalar::<_, i64>(sql).fetch_one(&self.w.pool).await? >= n {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        bail!("fewer than {n} notices waited for the account, so this story shows nothing")
    }

    /// Both clubs of these months have asked for the card, and the provider keeps its answers back.
    pub async fn is_being_asked(&self, months: &[usize], times: usize) -> Result<()> {
        for _ in 0..600 {
            if self.asked_and_refused(months).await?.0 == times {
                let (open,): (i64,) = sqlx::query_as("SELECT count(*) FROM billing.payment WHERE state = 'sent'").fetch_one(&self.w.pool).await?;
                ensure!(open >= i64::try_from(months.len())?, "the answers were not kept back, so this story shows nothing");
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("the provider was not asked {times} times for {months:?}")
    }

    /// The payer disputes everything that these months have ever paid and that Harbor knows of. At the same moment the
    /// provider gives the answers it had kept back. Says which of Harbor's payments are disputed.
    pub async fn all_is_disputed_while_answers_come(&self, months: &[usize]) -> Result<Vec<String>> {
        let mut disputed = Vec::new();
        for c in self.w.book().await?.charges {
            let payment = self.w.get(&format!("/v1/payments/{}", c.reference)).await?;
            if payment["state"] == "paid" && months.iter().any(|m| payment["account_id"] == self.months[*m].account) {
                self.w.bank(Event::Chargeback { payment: c.psp, reason: "10.4 Other fraud".into() }).await?;
                disputed.push(c.reference);
            }
        }
        let answers = async {
            self.w.bank(Event::AnswersWait { on: false }).await?;
            Ok::<_, anyhow::Error>(())
        };
        let (sent, ()) = tokio::try_join!(self.w.deliver_together(), answers)?;
        ensure!(sent.len() >= disputed.len(), "fewer notices were sent than payments are disputed: {sent:?}");
        ensure!(sent.iter().all(|s| (200..300).contains(&s.status)), "Harbor did not take every notice: {sent:?}");
        Ok(disputed)
    }

    /// What Harbor says about each payment of a month's account.
    pub async fn payment_states(&self, month: usize) -> Result<Vec<String>> {
        let page = self.w.get(&format!("/v1/payments?account_id={}&limit=200", self.months[month].account)).await?;
        Ok(list(&page["payments"]).iter().map(|p| string(p, "/state")).collect())
    }

    /// Harbor shows an open dispute at each of these payments, and only one.
    pub async fn each_shows_its_dispute(&self, payments: &[String]) -> Result<()> {
        for payment in payments {
            let shown = self.w.get(&format!("/v1/payments/{payment}")).await?;
            let disputes = list(&shown["disputes"]);
            ensure!(disputes.len() == 1 && disputes[0]["state"] == "open", "A DISPUTE IS LOST: this payment is disputed, and Harbor shows {disputes:?}");
        }
        Ok(())
    }

    async fn only_payment(&self, month: usize) -> Result<String> {
        let asked = self.asked_for(&self.months[month]).await?;
        let [paid] = asked.as_slice() else { bail!("there was to be one payment, and there are {asked:?}") };
        Ok(paid.psp.clone())
    }

    pub async fn is_reported_as_fraud(&self, month: usize) -> Result<()> {
        self.w.bank(Event::FraudReported { payment: self.only_payment(month).await? }).await?;
        self.w.deliver().await.map(drop)
    }

    /// The provider says that it deleted this card, and Harbor hears of it. Gives how often it was asked for until then.
    pub async fn card_is_gone(&self, month: usize) -> Result<usize> {
        self.w.bank(Event::StoredIsGone { token: self.months[month].token() }).await?;
        self.w.deliver().await?;
        Ok(self.charges_to_the_card(month).await?.len())
    }

    /// No club asked for this card again. The stand-in provider would still take it, so that such a charge is seen.
    pub async fn nobody_asks_for_what_is_gone(&self, month: usize, before: usize) -> Result<()> {
        let asked = self.charges_to_the_card(month).await?;
        ensure!(asked.len() == before, "the provider was asked for a card that is gone: {:?}", &asked[before..]);
        Ok(())
    }

    async fn charges_to_the_card(&self, month: usize) -> Result<Vec<Charge>> {
        let token = self.months[month].token();
        Ok(self.w.book().await?.charges.into_iter().filter(|c| c.token == token).collect())
    }

    /// A debit that had arrived is taken back, because the payer says that they never allowed it.
    pub async fn debit_comes_back(&self, month: usize) -> Result<()> {
        let payment = self.only_payment(month).await?;
        self.w.bank(Event::Chargeback { payment: payment.clone(), reason: "debit_not_authorized".into() }).await?;
        self.w.bank(Event::DisputeLost { payment }).await?;
        self.w.deliver().await.map(drop)
    }

    /// So many months were taken for this one, each once, in full and from its payer, and nothing else was asked for.
    pub async fn has_paid(&self, month: usize, times: usize) -> Result<()> {
        let m = &self.months[month];
        let asked = self.asked_for(m).await?;
        let right = |c: &Charged| c.amount == m.amount && c.state == State::Taken && c.shopper == m.shopper;
        ensure!(asked.len() == times && asked.iter().all(right), "{m:?} has to be taken {times} times, and the provider was asked for {asked:?}");
        Ok(())
    }

    /// The bill of a month is not paid, and the check after this run and the list of debts both name it.
    pub async fn is_left_over(&self, month: usize, run: &str) -> Result<()> {
        let m = &self.months[month];
        let check = self.w.get(&format!("/v1/billing/runs/{run}/check")).await?;
        let named = list(&check["listed"]).iter().any(|l| l["account_id"] == m.account && l["reason"] == "not_paid" && number(l, "/amount_minor") == m.amount);
        ensure!(named, "NOBODY IS TOLD: the check after the run does not name {m:?}: {check}");
        let debts = self.w.get(&format!("/v1/billing/debts?club_id={}&limit=200", self.clubs[m.club])).await?;
        ensure!(list(&debts["debts"]).iter().any(|d| d["account_id"] == m.account), "NOBODY IS TOLD: {m:?} is on no list of debts: {debts}");
        Ok(())
    }

    /// A bill that nothing can pay is on the list of debts of its club, and the check after the run names it with its amount.
    async fn waits_for_a_person(&self, m: &Month) -> Result<()> {
        let club = &self.clubs[m.club];
        let debts = self.w.get(&format!("/v1/billing/debts?club_id={club}&limit=200")).await?;
        let owed = list(&debts["debts"])
            .iter()
            .find(|d| d["account_id"] == m.account)
            .with_context(|| format!("NOBODY IS TOLD: {m:?} is on no list of debts: {debts}"))?;
        ensure!(number(owed, "/open_minor") == m.amount, "the list of debts has another amount for {m:?}: {owed}");
        let runs = self.w.get(&format!("/v1/billing/runs?club_id={club}")).await?;
        let run = list(&runs).first().context("the club has no run")?;
        ensure!(run["left_over"].as_i64() > Some(0), "the run says that nobody is left over: {run}");
        let check = self.w.get(&format!("/v1/billing/runs/{}/check", string(run, "/id"))).await?;
        let named = list(&check["listed"]).iter().any(|l| l["account_id"] == m.account && l["reason"] == "not_paid" && number(l, "/amount_minor") == m.amount);
        ensure!(named, "NOBODY IS TOLD: the check after the run does not name {m:?}: {check}");
        Ok(())
    }

    /// What Harbor has for a month that was not taken: its membership, who charges the club, and what its runs did.
    async fn what_stands_at(&self, m: &Month) -> Result<Value> {
        let found: (Value,) = sqlx::query_as(
            "SELECT jsonb_build_object(
               'memberships', (SELECT jsonb_agg(to_jsonb(x) || jsonb_build_object('harbor_from', billing.harbor_from(x.id))) FROM memberships.membership x WHERE x.account_id = $1::uuid),
               'charged_by', (SELECT jsonb_agg(to_jsonb(r)) FROM platform.run_by r WHERE r.club_id = $2::uuid),
               'runs', (SELECT jsonb_agg(to_jsonb(r)) FROM billing.run r WHERE r.club_id = $2::uuid),
               'items', (SELECT jsonb_agg(to_jsonb(i)) FROM billing.run_item i WHERE i.account_id = $1::uuid))",
        )
        .bind(&m.account)
        .bind(&self.clubs[m.club])
        .fetch_one(&self.w.pool)
        .await?;
        Ok(found.0)
    }

    /// Every sum of a run is of one currency, and holds nothing of another.
    pub async fn no_sum_is_mixed(&self, run: &str, club: usize) -> Result<()> {
        let all = self.w.get(&format!("/v1/billing/runs/{run}")).await?;
        let mut by: BTreeMap<&str, i64> = BTreeMap::new();
        for m in self.months.iter().filter(|m| m.club == club) {
            *by.entry(m.currency).or_default() += m.amount;
        }
        let (currency, total) = (string(&all, "/currency"), number(&all, "/total_minor"));
        let own = by.get(currency.as_str()).copied().unwrap_or_default();
        ensure!(total == own, "ONE SUM OVER TWO CURRENCIES: the run says {total} {currency}, and its bills are {by:?}");
        Ok(())
    }

    /// What was paid out, taken together from the pages of all clubs, is what moved at the provider, each in its currency.
    pub async fn payouts_are_right(&self) -> Result<()> {
        let book = self.w.book().await?;
        let mut there: Vec<(String, i64, String)> = Vec::new();
        for m in book.moves.iter().filter(|m| m.batch.is_some()) {
            let c = book.charges.iter().find(|c| c.psp == m.psp).context("the provider paid out a charge it does not have")?;
            there.push((if m.by.is_empty() { m.psp.clone() } else { m.by.clone() }, m.amount, c.currency.clone()));
        }
        let mut here = Vec::new();
        for club in &self.clubs {
            let page = self.w.get(&format!("/v1/billing/matching?club_id={club}")).await?;
            for payout in list(&page["payouts"]) {
                let lines = self.w.get(&format!("/v1/billing/payouts/{}", string(payout, "/id"))).await?;
                let mut net = 0;
                for l in list(&lines) {
                    if l["kind"] == "fee" {
                        net += number(l, "/gross_minor") - number(l, "/fee_minor");
                        continue;
                    }
                    ensure!(l["problem"].is_null(), "Harbor cannot place a line of a payout: {l}");
                    ensure!(l["currency"] == payout["currency"], "a line is in another currency than its payout: {l} in {payout}");
                    net += number(l, "/gross_minor") - number(l, "/fee_minor");
                    here.push((string(l, "/provider_ref"), number(l, "/gross_minor"), string(l, "/currency")));
                }
                ensure!(net == number(payout, "/net_minor"), "the lines of a payout come to {net}: {payout}");
            }
        }
        there.sort();
        here.sort();
        ensure!(here == there, "the payouts hold {here:?}, and the provider paid out {there:?}");
        Ok(())
    }

    /// Every club has the money of its own payments in its books and nobody else's. What names no payment waits, and the parts
    /// and what waits come to what the provider paid out. Gives the lines that wait.
    pub async fn each_has_its_own_part(&self, waits: i64) -> Result<Vec<String>> {
        self.payouts_are_right().await?;
        let elsewhere: Vec<(String, String)> = sqlx::query_as(
            "SELECT l.provider_ref, v.club_id::text FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
             WHERE l.kind <> 'fee' AND v.club_id IS DISTINCT FROM (SELECT p.club_id FROM billing.payment p LEFT JOIN billing.refund r ON r.payment_id = p.id
               WHERE l.provider_ref IN (p.provider_ref, r.provider_ref) LIMIT 1)",
        )
        .fetch_all(&self.w.pool)
        .await?;
        ensure!(elsewhere.is_empty(), "these are in the books of a club whose payment they are not: {elsewhere:?}");
        let book = self.w.book().await?;
        let whole = book.payouts.iter().map(|p| book.net(p)).sum::<i64>();
        let shared = self.w.send(FINANCE, "GET", "/v1/billing/shared-payouts", &[], None).await?.done()?;
        let (mut all, mut open) = (0, Vec::new());
        for payout in list(&shared["payouts"]) {
            let parts: i64 = list(&payout["parts"]).iter().map(|p| number(p, "/net_minor")).sum();
            let (net, left) = (number(payout, "/net_minor"), number(payout, "/waiting_minor"));
            ensure!(parts + left == net, "the parts come to {parts}, {left} waits, and the payout is {net}: {payout}");
            all += net;
            open.extend(list(&payout["lines"]).iter().map(|l| (string(l, "/id"), number(l, "/gross_minor") - number(l, "/fee_minor"))));
        }
        ensure!(all == whole, "the provider paid out {whole}, and Harbor says {all}");
        let left: i64 = open.iter().map(|l| l.1).sum();
        ensure!(left == waits, "{left} waits for a person and not {waits}: {open:?}");
        let sql = "SELECT coalesce(sum(amount_minor) FILTER (WHERE ledger_code = 'bank'), 0)::bigint, coalesce(sum(amount_minor) FILTER (WHERE ledger_code = 'unmatched'), 0)::bigint FROM billing.ledger_entry";
        let (bank, unmatched): (i64, i64) = sqlx::query_as(sql).fetch_one(&self.w.pool).await?;
        ensure!(
            (bank, unmatched) == (whole - waits, 0),
            "{whole} came to the bank and {waits} waits. The books have {bank}, and {unmatched} that fits nothing"
        );
        Ok(open.into_iter().map(|l| l.0).collect())
    }

    /// Somebody says that a line belongs to a club, and that such fees go there from now on.
    pub fn goes_to(&self, line: &str, club: usize) -> Press {
        Press::new(
            format!("/v1/billing/shared-lines/{line}/club"),
            json!({ "club_id": self.clubs[club], "note": "The office pays such fees", "from_now_on": true }),
        )
    }

    /// Gives a payment back in full, and it leaves in the currency it came in.
    pub async fn give_back(&self, month: usize) -> Result<()> {
        let (payment, m) = (string(&self.payment_of(month).await?, "/id"), &self.months[month]);
        let what = json!({ "reason": "Asked at the desk", "owes_less": true });
        self.w.post_as(FINANCE, &format!("/v1/payments/{payment}/refunds"), what).await?.done()?;
        self.w.deliver().await?;
        let book = self.w.book().await?;
        let there = book.charges.iter().find(|c| c.reference == payment).context("the payment is not at the provider")?;
        let back: Vec<_> = book.refunds.iter().filter(|r| r.payment == there.psp).map(|r| (r.amount, r.state)).collect();
        ensure!(back == [(m.amount, Back::Given)], "{m:?} was given back as {back:?}");
        let said = self.w.get(&format!("/v1/payments/{payment}")).await?;
        let known: Vec<_> = list(&said["refunds"]).iter().map(|r| (number(r, "/amount_minor"), string(r, "/state"))).collect();
        ensure!(known == [(m.amount, "done".to_string())], "Harbor says the refund of {m:?} is {known:?}");
        Ok(())
    }

    /// The power goes, Harbor starts again, and nights pass in which nobody does anything. Nothing more is taken.
    pub async fn proven(mut self, clubs: &[usize]) -> Result<()> {
        self.each_was_taken_once(clubs).await?;
        self.w.power_cut().await?;
        self.w.start().await?;
        self.w.days(3).await?;
        self.each_was_taken_once(clubs).await
    }
}

/// Does all of them at once, and fails with the first that failed.
async fn futures<F: Future<Output = Result<()>>>(all: Vec<F>) -> Result<()> {
    let mut all: Vec<_> = all.into_iter().map(|f| Some(Box::pin(f))).collect();
    std::future::poll_fn(|cx| {
        for slot in &mut all {
            if let Some(f) = slot
                && let std::task::Poll::Ready(done) = f.as_mut().poll(cx)
            {
                *slot = None;
                done?;
            }
        }
        if all.iter().all(Option::is_none) { std::task::Poll::Ready(Ok(())) } else { std::task::Poll::Pending }
    })
    .await
}
