//! A club that Harbor bills already, and that goes on getting files from the system it had before. That
//! system billed a month at the same provider. Its files can be older than that, leave the last billed day
//! out, or give a membership another number, and none of it may make anybody pay for a day twice.
//!
//! What was paid for is counted for each person, plan and day, in a book of its own.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Days, Months, NaiveDate};
use serde_json::{Value, json};

use crate::bank::{Back, Next, State};
use crate::old::KEY as OLD_KEY;
use crate::plain;
use crate::random::Dice;
use crate::world::{FINANCE, MERCHANT, Member, PRICE, World, list, shopper, string, token};

/// Which last day a file gives a membership.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastDay {
    /// As the old system has it now, with what it took.
    True,
    /// The file was written before that system billed March.
    Earlier,
    /// The same, and it is older by some months.
    LongAgo,
    /// The column is empty, although the payments are there.
    Missing,
}

/// Which numbers a file gives the memberships. The same turn gives the same numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Numbers {
    Same,
    New(u8),
    /// One child of the family has a new one, and the other and their parent have not.
    NewForOneChild(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct File {
    pub last_day: LastDay,
    pub numbers: Numbers,
    /// It says that everybody was frozen for some days of the month that is billed already.
    pub frozen: bool,
    /// It leaves out what the old system took, as many exports do.
    pub without_payments: bool,
    pub overwrite: bool,
}

impl File {
    pub const TRUE: Self = Self { last_day: LastDay::True, numbers: Numbers::Same, frozen: false, without_payments: false, overwrite: false };

    pub fn day(self, last_day: LastDay) -> Self {
        Self { last_day, ..self }
    }

    pub fn numbers(self, numbers: Numbers) -> Self {
        Self { numbers, ..self }
    }

    pub fn frozen(self) -> Self {
        Self { frozen: true, ..self }
    }

    pub fn without_payments(self) -> Self {
        Self { without_payments: true, ..self }
    }

    pub fn overwrites(self) -> Self {
        Self { overwrite: true, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Load(File),
    /// Harbor bills the month of today.
    Run,
    /// The same, and the file is loaded after the preview and before the start.
    RunAfterLoad(File),
    /// The same, and the file is loaded while the run goes on.
    RunDuringLoad(File),
    /// A person says that what waits in the last file is what Harbor has under another number, and the file is loaded again.
    SaysSame,
    /// The next charge of the family is refused, so Harbor tries again on a later day.
    CardRefuses,
    Nights(u32),
    NextMonth,
}

impl Step {
    fn with(self, without_payments: bool) -> Self {
        let file = |f: File| File { without_payments, ..f };
        match self {
            Self::Load(f) => Self::Load(file(f)),
            Self::RunAfterLoad(f) => Self::RunAfterLoad(file(f)),
            Self::RunDuringLoad(f) => Self::RunDuringLoad(file(f)),
            other => other,
        }
    }
}

/// A membership with one person in it, as the old system has it.
struct Held {
    number: String,
    payer: usize,
    /// The person's key in the old system, and their name.
    who: String,
    name: String,
    /// The provider's number of what that system took for March.
    march: String,
}

pub struct Club {
    w: World,
    held: Vec<Held>,
    last: File,
}

/// The day on which everybody joined.
const JOINED: &str = "2030-08-01";

fn march() -> Result<(NaiveDate, NaiveDate)> {
    Ok(("2031-03-01".parse()?, "2031-03-31".parse()?))
}

fn length(day: NaiveDate) -> i64 {
    let first = day.with_day(1).unwrap_or(day);
    (first + Months::new(1) - first).num_days()
}

impl Club {
    /// Somebody alone, and a parent with two children who all hold the same plan. The old system bills March
    /// for each of them, and its true files are loaded. Harbor bills the club from then on.
    pub async fn open(first: File) -> Result<Self> {
        let w = World::open(vec![Member::card(); 2]).await?;
        let held = |number: &str, payer, who: &str, name: &str| Held { number: number.into(), payer, who: who.into(), name: name.into(), march: String::new() };
        let held = vec![held("M0", 0, "P0", "Ada0"), held("M1", 1, "P1", "Ada1"), held("M1a", 1, "P1a", "Bea1"), held("M1b", 1, "P1b", "Cal1")];
        let mut club = Self { w, held, last: first };
        club.w.told[1].monthly = 3 * PRICE;
        for n in 0..club.held.len() {
            club.held[n].march = club.old_system_takes_march(&club.held[n]).await?;
        }
        club.w.month_is_billed()?;
        club.w.deliver().await?;
        club.w.bring(club.files(first)).await.context("loading the true files")?;
        // The two children are new. Where nobody is billed without a person's word, somebody says that they are not the parent.
        if club.answer(false).await? {
            club.w.bring(club.files(first)).await.context("loading the children")?;
        }
        // New memberships from another system are charged there until somebody says otherwise, and here Harbor does it.
        sqlx::query("DELETE FROM platform.run_by").execute(&club.w.pool).await?;
        let (known,): (i64,) = sqlx::query_as("SELECT count(*) FROM memberships.membership").fetch_one(&club.w.pool).await?;
        ensure!(known == 4, "Harbor has {known} memberships and not 4, so this story shows nothing");
        Ok(club)
    }

    async fn old_system_takes_march(&self, h: &Held) -> Result<String> {
        let reference = format!("OLD-{}-203103", h.number);
        let body = json!({
            "merchantAccount": MERCHANT, "amount": { "value": PRICE, "currency": "USD" }, "reference": reference, "shopperReference": shopper(h.payer),
            "paymentMethod": { "storedPaymentMethodId": token(h.payer) }, "shopperInteraction": "ContAuth", "recurringProcessingModel": "Subscription",
        });
        let to = format!("{}/checkout/v72/payments", self.w.provider.url);
        let said: Value = self
            .w
            .http
            .post(to)
            .header("x-api-key", OLD_KEY)
            .header("idempotency-key", &reference)
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        ensure!(string(&said, "/resultCode") == "Authorised", "the old system could not take March: {said}");
        Ok(string(&said, "/pspReference"))
    }

    fn number(h: &Held, numbers: Numbers) -> String {
        match numbers {
            Numbers::New(turn) => format!("NEW{turn}-{}", h.number),
            Numbers::NewForOneChild(turn) if h.name == "Bea1" => format!("NEW{turn}-{}", h.number),
            _ => h.number.clone(),
        }
    }

    fn files(&self, file: File) -> Vec<(&'static str, String)> {
        let mut people = String::from("id,first_name,last_name,birth_date\n");
        let mut memberships = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n");
        let mut covered = String::from("id,membership_id,person_id\n");
        let mut methods = String::from("id,payer_person_id,club_id,provider,token_ref,payer_ref,kind,label,last_four,is_default,merchant_account\n");
        let mut payments = String::from(
            "id,payer_person_id,club_id,membership_id,paid_on,period_from,period_to,kind,cause,result,amount,currency,provider,payment_ref,merchant_account\n",
        );
        let mut freezes = String::from("id,membership_id,starts_on,ends_on,reason\n");
        let through = match file.last_day {
            LastDay::True => "2031-03-31",
            LastDay::Earlier => "2031-02-28",
            LastDay::LongAgo => "2030-11-30",
            LastDay::Missing => "",
        };
        for h in &self.held {
            let (number, payer) = (Self::number(h, file.numbers), h.payer);
            people += &format!("{},{},Moss,1980-02-03\n", h.who, h.name);
            memberships += &format!("{number},L1,C1,P{payer},active,{JOINED},{through},129.00,USD\n");
            covered += &format!("{},{number},{}\n", number.replacen('M', "MP", 1), h.who);
            if !file.without_payments && matches!(file.last_day, LastDay::True | LastDay::Missing) {
                payments += &format!(
                    "C-{},P{payer},C1,{number},2031-03-03,2031-03-01,2031-03-31,card,recurring,paid,129.00,USD,adyen,{},{MERCHANT}\n",
                    h.march, h.march
                );
            }
            if file.frozen {
                freezes += &format!("F-{number},{number},2031-03-10,2031-03-20,Away\n");
            }
        }
        for n in 0..2 {
            methods += &format!("T{n},P{n},C1,adyen,{},{},card,Ending 100{n},100{n},true,{MERCHANT}\n", token(n), shopper(n));
        }
        vec![
            ("harbor.json", "{ \"format\": \"harbor-import\", \"version\": 1, \"source\": \"old\" }".to_string()),
            ("clubs.csv", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\n".into()),
            ("plans.csv", "id,name,billing_cadence\nL1,One Club,monthly\n".into()),
            ("people.csv", people),
            ("memberships.csv", memberships),
            ("membership_people.csv", covered),
            ("freezes.csv", freezes),
            ("payment_methods.csv", methods),
            ("payments.csv", payments),
        ]
    }

    /// Loads a file. A clear no is an answer as well, and then nothing of it may have changed what anybody pays.
    async fn load(&self, file: File) -> Result<()> {
        match self.w.bring_with(self.files(file), file.overwrite).await {
            Err(e) if format!("{e:#}").contains(" ended with ") => eprintln!("{file:?} was refused: {e:#}"),
            said => {
                said.with_context(|| format!("loading {file:?}"))?;
                self.is_in_or_waits(file).await?;
            }
        }
        Ok(())
    }

    /// The last import, and what of it waits for a person.
    async fn waiting(&self) -> Result<(String, Vec<Value>)> {
        let all = self.w.get("/v1/imports").await?;
        let last = list(&all).iter().max_by_key(|i| string(i, "/created_at")).context("there was no import")?.clone();
        let waits = list(&last["preview"]).iter().filter(|c| c["file"] == "memberships").flat_map(|c| list(&c["waiting"]).to_vec()).collect();
        Ok((string(&last, "/id"), waits))
    }

    /// Each membership of a file is in Harbor afterwards, or a person is shown whose it is and what it costs. A row
    /// that is wrong in itself is on the list of what was refused. Its people are billed under their old number.
    async fn is_in_or_waits(&self, file: File) -> Result<()> {
        let known: Vec<(String,)> = sqlx::query_as("SELECT source_key FROM platform.import_record WHERE file = 'memberships'").fetch_all(&self.w.pool).await?;
        let (import, waits) = self.waiting().await?;
        let refused = self.w.get(&format!("/v1/imports/{import}/problems?file=memberships")).await?;
        for h in &self.held {
            let number = Self::number(h, file.numbers);
            let shown = |w: &&Value| w["number"] == number.as_str() && string(w, "/person").contains(&h.name) && w["amount_minor"] == PRICE;
            let wrong = |p: &&Value| p["severity"] == "refused" && p["old_id"] == number.as_str() && file.last_day != LastDay::True;
            let told = known.iter().any(|k| k.0 == number) || waits.iter().any(|w| shown(&w)) || list(&refused).iter().any(|p| wrong(&p));
            ensure!(told, "NOBODY IS TOLD: {number} of {} is not in Harbor after {file:?}, and what waits is {waits:?}", h.name);
        }
        Ok(())
    }

    /// Somebody who signed in answers for everything that waits. A key may not. Gives whether anything did.
    async fn answer(&self, same: bool) -> Result<bool> {
        let (import, waits) = self.waiting().await?;
        if waits.is_empty() {
            return Ok(false);
        }
        let choices: Vec<Value> = waits.iter().map(|w| json!({ "number": w["number"], "other": w["other"], "same": same })).collect();
        ensure!(!same || waits.iter().all(|w| w["other"].is_string()), "NOBODY IS TOLD which membership this could be: {waits:?}");
        let (path, body) = (format!("/v1/imports/{import}/arrivals"), json!({ "choices": choices }));
        let said = self.w.send(0, "POST", &path, &[World::fresh_key()], Some(body.clone())).await?;
        ensure!(said.status == 403, "a key said whom Harbor charges: {} was answered {}: {}", said.to, said.status, said.body);
        self.w.post_as(FINANCE, &path, body).await?.done()?;
        Ok(true)
    }

    /// Bills the month of today. A second run of a month can be refused.
    async fn run(&mut self, before: Option<File>, during: Option<File>) -> Result<()> {
        let mut run = match self.w.preview().await {
            Err(e) if format!("{e:#}").contains("was answered 409") => {
                eprintln!("no run: {e:#}");
                for file in before.into_iter().chain(during) {
                    self.load(file).await?;
                }
                return Ok(());
            }
            run => run?,
        };
        if let Some(file) = before {
            self.load(file).await?;
        }
        let start = json!({ "action": "start" });
        let (began, loaded) = tokio::join!(self.w.act(&run, start.clone()), async {
            match during {
                Some(file) => self.load(file).await,
                None => Ok(()),
            }
        });
        loaded?;
        if let Err(e) = began {
            // What the preview showed is not so any more, and then it has to be worked out again.
            ensure!(before.is_some() && format!("{e:#}").contains("was answered 4"), "the run did not begin: {e:#}");
            run = self.w.preview().await?;
            self.w.act(&run, start).await?;
        }
        self.w.finished(&run).await
    }

    async fn step(&mut self, step: Step) -> Result<()> {
        if let Step::Load(file) | Step::RunAfterLoad(file) | Step::RunDuringLoad(file) = step {
            self.last = file;
        }
        match step {
            Step::SaysSame => {
                if self.answer(true).await? {
                    self.load(self.last).await?;
                }
                Ok(())
            }
            Step::Load(file) => self.load(file).await,
            Step::Run => self.run(None, None).await,
            Step::RunAfterLoad(file) => self.run(Some(file), None).await,
            Step::RunDuringLoad(file) => self.run(None, Some(file)).await,
            Step::CardRefuses => self.w.next(1, vec![Next::Refuse("12".into())]).await,
            Step::Nights(nights) => self.w.days(nights).await,
            Step::NextMonth => {
                let first = self.w.today()?.with_day(1).context("a month has a first day")? + Months::new(1);
                self.w.until(&(first + Days::new(1)).to_string(), true).await
            }
        }
    }

    /// What both systems billed for each person and day, against one price. Then what the provider took from each
    /// payer, against the same price for everybody they pay for, since that needs no word of Harbor's.
    async fn paid_twice(&self) -> Result<Vec<String>> {
        let mut days: BTreeMap<(String, NaiveDate), f64> = BTreeMap::new();
        let mut add = |name: &str, first: NaiveDate, last: NaiveDate, amount: i64| {
            let many = (last - first).num_days() + 1;
            for day in first.iter_days().take_while(|d| *d <= last) {
                *days.entry((name.to_string(), day)).or_default() += amount as f64 / many as f64;
            }
        };
        // The old system billed every month since they joined.
        let (first, last) = march()?;
        let mut month: NaiveDate = JOINED.parse()?;
        while month <= last {
            for h in &self.held {
                add(&h.name, month, month + Months::new(1) - Days::new(1), PRICE);
            }
            month = month + Months::new(1);
        }
        let billed: Vec<(String, NaiveDate, NaiveDate, i64)> = sqlx::query_as(
            "SELECT p.first_name, l.period_start, l.period_end, (CASE WHEN i.kind = 'credit_note' THEN -1 ELSE 1 END) * (l.net_minor + l.tax_minor)
             FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
             JOIN (SELECT DISTINCT membership_id, person_id FROM memberships.membership_person) c ON c.membership_id = l.membership_id
             JOIN people.person p ON p.id = c.person_id WHERE l.period_start IS NOT NULL ORDER BY i.created_at",
        )
        .fetch_all(&self.w.pool)
        .await?;
        for (name, first, last, amount) in &billed {
            add(name, *first, *last, *amount);
        }
        let mut wrong = Vec::new();
        let mut told = HashSet::new();
        for ((name, day), amount) in &days {
            // Each bill is rounded to a cent.
            let price = PRICE as f64 / length(*day) as f64;
            if *amount > price + 2.0 && told.insert((name.clone(), day.year(), day.month())) {
                wrong.push(format!("{name} was billed {:.2} prices for {day}, by both systems together", amount / price));
            }
        }
        let book = self.w.book().await?;
        for payer in 0..2 {
            let theirs = |psp: &str| book.charges.iter().any(|c| c.psp == psp && c.shopper == shopper(payer));
            let taken: i64 = book.charges.iter().filter(|c| c.shopper == shopper(payer) && c.state == State::Taken).map(|c| c.amount).sum();
            let back: i64 = book.refunds.iter().filter(|r| r.state == Back::Given && theirs(&r.payment)).map(|r| r.amount).sum();
            let people = self.held.iter().filter(|h| h.payer == payer).count() as i64;
            let once = plain::months(people * PRICE, first, self.w.today()?);
            if taken - back > once {
                wrong.push(format!("the provider took {} from Ada{payer} in all, and once is {once}", taken - back));
            }
        }
        Ok(wrong)
    }

    /// What everybody paid when nothing was wrong with the files: each month once, and nobody left out.
    pub async fn paid_each_month_once(&self) -> Result<()> {
        let (first, _) = march()?;
        let book = self.w.book().await?;
        for (payer, people) in [(0, 1), (1, 3)] {
            let taken: i64 = book.charges.iter().filter(|c| c.shopper == shopper(payer) && c.state == State::Taken).map(|c| c.amount).sum();
            let once = plain::months(people * PRICE, first, self.w.today()?);
            ensure!(taken == once, "the provider took {taken} from Ada{payer} in all, and once is {once}");
        }
        Ok(())
    }

    /// Goes through the steps, and stops after the first that made somebody pay twice.
    pub async fn lives(&mut self, steps: &[Step]) -> Result<()> {
        for (n, step) in steps.iter().enumerate() {
            self.step(*step).await.with_context(|| format!("{step:?}, after {:?}", &steps[..n]))?;
            let wrong = self.paid_twice().await?;
            ensure!(wrong.is_empty(), "PAID TWICE after {:?}:\n  {}", &steps[..=n], wrong.join("\n  "));
            ensure!(!self.who_charges_has_changed().await?, "NOBODY CHARGES THEM after {:?}: a file gave the club back to the old system", &steps[..=n]);
        }
        Ok(())
    }

    /// Harbor charges this club. Only a person may change that, and never a file.
    async fn who_charges_has_changed(&self) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM platform.run_by WHERE area = 'payments' AND runner = 'there')";
        Ok(sqlx::query_as::<_, (bool,)>(sql).fetch_one(&self.w.pool).await?.0)
    }

    /// The seven rules of every story, after a stop and a start.
    pub async fn proven(self) -> Result<()> {
        self.w.proven().await
    }
}

/// A club of its own that goes through these steps to the end. When one of its files names no payments, none of
/// them ever did, or Harbor would know them from the first.
pub async fn told(steps: &[Step]) -> Result<()> {
    let names_none = |s: &Step| matches!(s, Step::Load(f) | Step::RunAfterLoad(f) | Step::RunDuringLoad(f) if f.without_payments);
    let without_payments = steps.iter().any(names_none);
    let steps: Vec<Step> = steps.iter().map(|s| s.with(without_payments)).collect();
    let steps = steps.as_slice();
    let mut club = Club::open(File { without_payments, ..File::TRUE }).await?;
    club.lives(steps).await?;
    club.proven().await
}

/// What happens in the club of a seed.
pub fn steps(seed: u64) -> Vec<Step> {
    let mut dice = Dice::new(seed);
    let mut months = 0;
    let mut steps: Vec<Step> = (0..6 + dice.below(5)).map(|_| any(&mut dice, &mut months)).collect();
    steps.push(Step::Run);
    steps
}

fn any(dice: &mut Dice, months: &mut u32) -> Step {
    let file = File {
        last_day: [LastDay::True, LastDay::Earlier, LastDay::LongAgo, LastDay::Missing][dice.below(4) as usize],
        numbers: [Numbers::Same, Numbers::Same, Numbers::New(1), Numbers::New(2), Numbers::NewForOneChild(3)][dice.below(5) as usize],
        frozen: dice.below(5) == 0,
        without_payments: dice.below(2) == 0,
        overwrite: dice.below(2) == 0,
    };
    match dice.below(11) {
        0..4 => Step::Load(file),
        10 => Step::SaysSame,
        4 => Step::Run,
        5 => Step::RunAfterLoad(file),
        6 => Step::RunDuringLoad(file),
        7 => Step::CardRefuses,
        8 if *months < 2 => {
            *months += 1;
            Step::NextMonth
        }
        _ => Step::Nights(1 + dice.below(3) as u32),
    }
}

/// Lives through the clubs of some seeds. One in which somebody pays twice is told again with fewer steps, for as long as there is patience.
pub async fn clubs(seeds: impl IntoIterator<Item = u64>, patience: Duration) -> Result<()> {
    let mut wrong = Vec::new();
    for seed in seeds {
        let mut left = steps(seed);
        let Err(mut why) = told(&left).await else { continue };
        let began = Instant::now();
        let mut n = 0;
        while n < left.len() && began.elapsed() < patience {
            let mut fewer = left.clone();
            fewer.remove(n);
            match told(&fewer).await {
                Err(e) if ["PAID TWICE", "NOBODY CHARGES", "NOBODY IS TOLD"].iter().any(|w| format!("{e:#}").contains(w)) => (left, why) = (fewer, e),
                _ => n += 1,
            }
        }
        eprintln!("PROOF_SEED={seed}: {left:?}\n{why:#}");
        wrong.push(seed);
    }
    ensure!(wrong.is_empty(), "somebody paid twice, or a rule was broken, in the clubs of the seeds {wrong:?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_gives_the_same_club_every_time() {
        assert_eq!(steps(7), steps(7));
        assert!((1..40).any(|s| steps(s) != steps(s + 1)));
        assert!((1..40).all(|s| steps(s).last() == Some(&Step::Run)));
    }

    #[test]
    fn a_month_has_its_length() {
        let day = |m, d| NaiveDate::from_ymd_opt(2031, m, d).unwrap();
        assert_eq!([length(day(2, 28)), length(day(3, 31)), length(day(4, 1))], [28, 31, 30]);
    }
}
