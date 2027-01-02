//! A club with members, the real Harbor program twice on one database, the stand-in provider, and
//! a clock that all of them share.

use std::collections::HashMap;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Days, NaiveDate, TimeDelta, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, MutexGuard};

use crate::bank::{Back, Book, Event, LIVE, Next, State, Stored};
use crate::beside::Before;
use crate::checks::{Bar, Bill, Books, Broken, GivenBack, Paid, PaidOut, Payer, Put, Shown, Unpaid};
use crate::cloud::{Cloud, Rented};
use crate::history::{self, Whose};
use crate::page::PAGE;
use crate::payouts::PageAsked;
use crate::reader::AtReader;
use crate::relay::{Cut, Relay};
use crate::shared::There;
use crate::stands::Asked;
use crate::teams::House;
use crate::{Deliver, Delivered, plain};

pub(crate) const MERCHANT: &str = "TidewaterCards";
/// The other account the club has at the provider. Harbor is not connected to it.
pub(crate) const ELSEWHERE: &str = "TidewaterSwimming";
/// The account of another company there, and the one with real money when the key alone says which it is.
pub(crate) const OTHERS: &str = "QuayCards";
const REAL: &str = "TidewaterReal";
/// The file with the keys.
const KEYS: &str = "keys.json";
pub const KEY: &str = "harbor-key";
/// The key of another company, and the one that is good where money is real.
pub(crate) const OTHER_KEY: &str = "other-key";
const REAL_KEY: &str = "real-key";
pub const NOTICE_KEY: &str = "44782def547aaa06c910c43932b1eb0c71fc68d9d0c057550c48ec2acf6ba056";
pub const PRICE: i64 = 12_900;
/// What a year costs somebody who pays by the year.
pub const YEAR: i64 = 120_000;
/// Every story begins on this day, in the middle of the day at the club.
const BEGINS: &str = "2031-03-03T15:00:00Z";
/// The club's days of grace, and one for the night they are looked at in.
const GRACE: i64 = 4;
const NOT_LATE: &str = "a bill that is not late";

/// As the install makes them. What Harbor changes tables with is not what it runs with.
const DATABASE_USERS: &str = "
    DO $$ BEGIN
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'harbor_owner') THEN CREATE ROLE harbor_owner LOGIN; END IF;
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'harbor_app') THEN CREATE ROLE harbor_app LOGIN; END IF;
    END $$;
    GRANT ALL ON DATABASE harbor TO harbor_owner;
";

/// No command of Harbor's works this long in a story, so one that does hangs.
const COMMAND_LIMIT: Duration = Duration::from_secs(300);

/// The alarm about a club that its payment provider refuses.
pub(crate) const REFUSED: &str = "charging_refused";
/// What Harbor logs when it took a payment and has heard nothing from the provider for three days.
pub const NO_WORD: &str = "news that never came";

/// The clock belongs to the database server, so one story runs at a time.
pub(crate) static LANE: Mutex<()> = Mutex::const_new(());

pub(crate) fn setting(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("{name} is not set. Start these tests with crates/harbor-proof/run.sh"))
}

/// What a browser shows again, and when its owner signed in.
type Session = (String, DateTime<Utc>);

pub(crate) struct Clock {
    file: std::fs::File,
    pub(crate) path: PathBuf,
}

impl Clock {
    pub(crate) fn open() -> Result<Self> {
        let path = PathBuf::from(setting("PROOF_CLOCK")?);
        let file = std::fs::File::options().read(true).write(true).open(&path).context("the clock file cannot be written")?;
        Ok(Self { file, path })
    }

    fn shift(&self) -> Result<i64> {
        let mut bytes = [0; 8];
        self.file.read_exact_at(&mut bytes, 0).context("reading the clock file")?;
        Ok(i64::from_le_bytes(bytes))
    }

    pub(crate) fn story_begins(&self) -> Result<()> {
        let begins: DateTime<Utc> = BEGINS.parse().context("the day the story begins")?;
        self.files_stay_open(0)?;
        self.set((begins - Utc::now()).num_seconds()).context("moving the clock")
    }

    /// In one write, so that nobody ever reads half of it.
    fn set(&self, seconds: i64) -> Result<()> {
        Ok(self.file.write_all_at(&seconds.to_le_bytes(), 0)?)
    }

    /// How much longer every file that Harbor writes stays open.
    fn files_stay_open(&self, millis: i64) -> Result<()> {
        Ok(self.file.write_all_at(&millis.to_le_bytes(), 8)?)
    }

    pub(crate) fn now(&self) -> Result<DateTime<Utc>> {
        Ok(Utc::now() + TimeDelta::seconds(self.shift()?))
    }
}

/// A member of the story's club, who pays with a card of their own unless the story says otherwise.
#[derive(Clone, Debug)]
pub struct Member {
    /// `visa`, a bank debit such as `sepadirectdebit`, or empty for nobody's.
    pub method: String,
    /// They have a second card, which is not the usual one.
    pub spare: bool,
    /// What they pay with is kept in the club's other account at the provider.
    pub elsewhere: bool,
    /// The old system took their February, and its files say so.
    pub paid_before: bool,
    /// They pay by the year, and a new one begins in March.
    pub yearly: bool,
    /// The last day the old system has billed.
    pub billed_through: &'static str,
    /// Their last day, when the file names one.
    pub leaves: &'static str,
    /// Another member pays 50.00 of theirs each month. The old system billed both until 10 March, and the files
    /// may say how much of it went to the other.
    pub half_there: Option<(usize, There)>,
}

impl Member {
    pub fn card() -> Self {
        Self {
            method: "visa".into(),
            spare: false,
            elsewhere: false,
            paid_before: false,
            yearly: false,
            billed_through: "2031-02-28",
            leaves: "",
            half_there: None,
        }
    }

    /// By a bank debit that is under way for days.
    pub fn debit() -> Self {
        Self { method: "sepadirectdebit".into(), ..Self::card() }
    }

    /// By a bank debit in the United States, which Adyen says at once that it has taken.
    pub fn ach() -> Self {
        Self { method: "ach".into(), ..Self::card() }
    }

    pub fn with_a_spare_card() -> Self {
        Self { spare: true, ..Self::card() }
    }

    /// Nobody knows what they pay with.
    pub fn with_nothing() -> Self {
        Self { method: String::new(), ..Self::card() }
    }

    pub fn by_the_year() -> Self {
        Self { yearly: true, ..Self::card() }
    }

    /// The old system has billed them half a year ahead.
    pub fn billed_ahead() -> Self {
        Self { billed_through: "2031-08-31", ..Self::card() }
    }

    pub fn who_paid_before(self) -> Self {
        Self { paid_before: true, ..self }
    }

    pub fn with_a_card_elsewhere() -> Self {
        Self { elsewhere: true, ..Self::card() }
    }

    fn merchant(&self) -> &'static str {
        if self.elsewhere { ELSEWHERE } else { MERCHANT }
    }
}

pub(crate) struct Program {
    pub(crate) child: Child,
    pub(crate) url: String,
}

/// What had come twice, once a person said that it is credit.
#[derive(Clone)]
pub(crate) struct Kept {
    pub(crate) at: DateTime<Utc>,
    pub(crate) account: String,
    pub(crate) amount: i64,
}

/// What the story knows about a member besides the member.
#[derive(Default)]
pub(crate) struct Told {
    pub(crate) name: String,
    /// How the provider knows them.
    pub(crate) shopper: String,
    /// A company that pays a part for this member. It has no person of its own.
    pub(crate) pays_for: Option<usize>,
    pub(crate) account: String,
    pub(crate) person: String,
    pub(crate) monthly: i64,
    /// Their record went into the one of this other member.
    pub(crate) gone_into: Option<usize>,
    pub(crate) owed_besides: i64,
    pub(crate) gifts_bought: i64,
    pub(crate) forgiven: i64,
    /// What the club gave them as credit, which nobody paid for.
    pub(crate) goodwill: i64,
    pub(crate) hand_in: i64,
    pub(crate) gifts_used: i64,
    pub(crate) gifts_as_credit: i64,
    pub(crate) gifts_spent: i64,
    /// Harbor charges them, and the system from before may not.
    pub(crate) with_harbor: bool,
    /// What that system took from them all the same.
    pub(crate) taken_wrongly: i64,
    /// What they paid on a page at a moment when Harbor could no longer prevent it.
    pub(crate) paid_late: i64,
}

/// The two who sign in at the desk. They do what a key may not, and each signs in again in time.
pub const FINANCE: usize = 2;
pub const MANAGER: usize = 3;

/// How the notices that wait are sent.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    OldestFirst,
    NewestFirst,
    Together,
}

pub struct World {
    pub(crate) clock: Clock,
    pub pool: PgPool,
    pub(crate) database: String,
    /// The way the running Harbors reach the database. Commands and the story go there directly.
    pub(crate) relay: Arc<Relay>,
    pub(crate) relayed: String,
    pub(crate) files: tempfile::TempDir,
    /// How often Harbor was installed anew on a server around a copy of the database, where each install has a name.
    pub(crate) installs: Option<usize>,
    pub(crate) provider: Program,
    pub(crate) harbor: Vec<Program>,
    /// The release from before runs, and not the one this story is about in the end.
    pub(crate) older: bool,
    /// Where Harbor finds Stripe, when that is what the club pays through.
    pub(crate) proxy: Option<String>,
    /// What a command may complain about in this story.
    pub grumbles: &'static [&'static str],
    /// Somebody looks every morning whether the provider refuses the club, and says that it works again.
    pub(crate) looked_after: bool,
    /// Harbor begins the months of this club by itself, so its servers have to come to the end of that before a day goes by.
    pub(crate) begins_by_itself: bool,
    /// Where Harbor is reached, one after the other.
    pub(crate) doors: Vec<String>,
    /// Harbor's functions, when the stories run on the path it takes on AWS.
    pub(crate) rented: Option<Rented>,
    /// The server that holds this club as one team of several, when the story has one.
    pub(crate) house: Option<Arc<House>>,
    /// The host name this team is asked for by.
    pub(crate) host: Option<String>,
    pub(crate) turn: AtomicUsize,
    pub(crate) http: reqwest::Client,
    pub(crate) keys: [String; 2],
    /// The sessions of the two people at the desk, and when each signed in.
    pub(crate) sessions: tokio::sync::Mutex<[Option<Session>; 2]>,
    pub club: String,
    pub(crate) provider_account: String,
    pub(crate) members: Vec<Member>,
    pub(crate) told: Vec<Told>,
    /// The last day of the last month that was billed.
    pub(crate) billed: Option<NaiveDate>,
    /// What each preview showed, by run and payer.
    pub(crate) previews: HashMap<(String, String), Value>,
    /// Credit that somebody got after the preview of a run and before their charge, by the run and the payer.
    pub(crate) credit_since: HashMap<(String, String), i64>,
    /// What a run named as left out for a payer, by the run and the payer.
    pub(crate) named_left_out: HashMap<(String, String), i64>,
    /// How much of a payer's credit nobody had decided about when this payment was asked for.
    pub(crate) undecided: HashMap<String, (i64, DateTime<Utc>)>,
    /// What came twice and is credit since somebody pressed for that, and it went through.
    pub(crate) kept: std::sync::Mutex<Vec<Kept>>,
    pub(crate) bars: Vec<Bar>,
    pub(crate) two_runs: Vec<(String, NaiveDate)>,
    /// Accounts at the provider that send their notices to an address of their own, by the name of the account and what
    /// Harbor calls it.
    pub(crate) own_address: Vec<(String, String)>,
    /// The system from before, when the story has one.
    pub(crate) old: Option<Before>,
    pub(crate) notice_times: u32,
    /// Somebody was given a page to pay on, so the nights look after those as well.
    pub(crate) pages: bool,
    /// Some days went by in which nothing happened, so what could be charged was.
    pub(crate) rested: bool,
    /// Nobody needs to read what every payer paid, because the story ended well or has said it.
    pub(crate) told_all: AtomicBool,
    /// The provider keeps its answers back, so whoever asked it goes on waiting.
    answers_wait: AtomicBool,
    /// The server of several teams holds it for all of them.
    _lane: Option<MutexGuard<'static, ()>>,
}

/// What staff can write into the club's account at the provider.
#[derive(Clone, Copy, Debug)]
pub enum Account {
    /// What it was from the beginning.
    First,
    /// Another merchant account of the same company, under the same key.
    OtherMerchant,
    /// The merchant account of another company, which has a key of its own.
    OtherCompany,
    /// The same merchant account in the other environment.
    OtherEnvironment,
}

/// The way to the stand-in provider, without the rest of the world.
pub struct ProviderSide {
    http: reqwest::Client,
    url: String,
}

impl ProviderSide {
    pub async fn bank(&self, event: Event) -> Result<()> {
        let said = self.http.post(format!("{}/bank/happen", self.url)).json(&event).send().await?;
        ensure!(said.status().is_success(), "at the provider: {}", said.text().await?);
        Ok(())
    }

    /// Sends the notices that wait, and gives what Harbor said to each.
    pub(crate) async fn delivers(&self, letters: &[Deliver]) -> Result<Vec<Delivered>> {
        let mut sent = Vec::new();
        for some in letters {
            let said = self.http.post(format!("{}/bank/deliver", self.url)).json(some).send().await?;
            ensure!(said.status().is_success(), "the notices could not be sent: {}", said.text().await?);
            sent.extend(said.json::<Vec<Delivered>>().await?);
        }
        Ok(sent)
    }

    pub(crate) async fn pages(&self) -> Result<Vec<PageAsked>> {
        Ok(self.http.get(format!("{}/bank/pages", self.url)).send().await?.json().await?)
    }

    /// Waits a while until so many answers are ready, where they are held.
    pub async fn answers_ready(&self, many: u32) -> Result<()> {
        for _ in 0..300 {
            if self.http.get(format!("{}/bank/answers", self.url)).send().await?.json::<u32>().await? >= many {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Reply {
    /// What was asked.
    pub to: String,
    pub status: u16,
    pub body: Value,
}

impl Reply {
    pub fn done(self) -> Result<Value> {
        ensure!((200..300).contains(&self.status), "{} was answered {}: {}", self.to, self.status, self.body);
        Ok(self.body)
    }

    /// Whether it was done. A no is an answer too, as long as it is said clearly. Whoever is not signed in, or sits before a
    /// locked screen, was told nothing about what they asked for.
    pub fn went(&self) -> Result<bool> {
        match self.status {
            200..300 => Ok(true),
            401 => bail!("{} was not even looked at: {}", self.to, self.body),
            400..500 => Ok(false),
            _ => bail!("{} was answered {}: {}", self.to, self.status, self.body),
        }
    }
}

pub fn string(v: &Value, path: &str) -> String {
    v.pointer(path).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// What Harbor says about a payment: what happened, and what a person has to do.
pub fn says(payment: &Value) -> String {
    format!("{} {}", string(payment, "/look"), string(payment, "/to_do")).trim().to_string()
}

pub(crate) fn number(v: &Value, path: &str) -> i64 {
    v.pointer(path).and_then(Value::as_i64).unwrap_or(0)
}

pub fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn token(n: usize) -> String {
    format!("TOK{n}")
}

pub fn spare(n: usize) -> String {
    format!("SPARE{n}")
}

/// The stored method behind a label such as `Ending 1003`. A spare one begins with a 2.
fn behind(label: &str) -> Option<String> {
    let ending: usize = label.rsplit(' ').next()?.parse().ok()?;
    Some(if ending < 2000 { token(ending % 1000) } else { spare(ending % 1000) })
}

/// The last four digits of a card, for the first, the spare and the new one of a member.
fn last_four(card: usize, n: usize) -> String {
    (card * 1_000 + n).to_string()
}

pub fn shopper(n: usize) -> String {
    format!("SHOP{n}")
}

/// A program that takes the time from the shared clock.
pub(crate) fn program(path: &Path, clock: &Path) -> Result<Command> {
    let mut c = Command::new(path);
    let load = if cfg!(target_os = "macos") { "DYLD_INSERT_LIBRARIES" } else { "LD_PRELOAD" };
    // With PROOF_FILES the disk has the same time. Without it five minutes never pass between two files, and nobody can let
    // go of a payment.
    c.env(load, setting("PROOF_SHIFT")?).env("PROOF_CLOCK", clock).env("PROOF_FILES", "yes").stdin(Stdio::null()).kill_on_drop(true);
    Ok(c)
}

/// The test that is running.
fn story() -> String {
    std::thread::current().name().unwrap_or("a story without a name").to_string()
}

/// A story that breaks something on purpose says which error Harbor logs then, in words that stand in it, and how often.
/// Every other error fails the stories, and so does one that comes more often or less: something else broke then.
pub fn causes(words: &str, times: usize) -> Result<()> {
    causes_between(words, times, times)
}

/// The same where it depends on who is faster how often Harbor tries.
pub fn causes_between(words: &str, least: usize, most: usize) -> Result<()> {
    writes_down("PROOF_CAUSED", &format!("{least}\t{most}\t{words}"))
}

/// One line of the story that is running, in a file for errors.py.
fn writes_down(file: &str, line: &str) -> Result<()> {
    use std::io::Write;
    let mut to = std::fs::File::options().append(true).open(setting(file)?).with_context(|| format!("{file} cannot be written"))?;
    to.write_all(format!("{}\t{line}\n", story()).as_bytes()).with_context(|| format!("writing to {file}"))
}

/// Takes away what earlier stories left, and makes an empty database. Gives its whole address.
pub(crate) async fn empty_database(name: &str) -> Result<String> {
    let server = setting("PROOF_DATABASE")?;
    let admin = PgPool::connect(&format!("{server}/postgres")).await.context("the database cannot be reached")?;
    // Whatever ended before this has no use for its own any more, and a night makes hundreds.
    let left: Vec<(String,)> =
        sqlx::query_as("SELECT datname::text FROM pg_database WHERE datname LIKE 'proof%' OR datname LIKE 'harbor\\_team\\_%' OR datname = 'harbor'")
            .fetch_all(&admin)
            .await?;
    for (gone,) in left {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP DATABASE {gone} WITH (FORCE)"))).execute(&admin).await.context("dropping a database")?;
    }
    // Each team had a user of its own.
    let left: Vec<(String,)> = sqlx::query_as("SELECT rolname::text FROM pg_roles WHERE rolname LIKE 'harbor\\_team\\_%'").fetch_all(&admin).await?;
    for (gone,) in left {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP ROLE {gone}"))).execute(&admin).await.context("dropping the user of a team")?;
    }
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}"))).execute(&admin).await.context("making a database")?;
    // One story is told at a time, so whatever the database writes down after this is of this one. waits.py reads it.
    let story = story().replace('\'', "");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DO $$ BEGIN RAISE LOG 'story: {story}'; END $$"))).execute(&admin).await.context("naming the story")?;
    if name == "harbor" {
        sqlx::raw_sql(DATABASE_USERS).execute(&admin).await.context("making the functions' users")?;
    }
    admin.close().await;
    Ok(format!("{server}/{name}"))
}

/// What a person puts in the secret on AWS, or in a file beside the server.
fn payment_keys() -> Value {
    let of = |key: &str| json!({ "api_key": key, "notice_secret": NOTICE_KEY });
    json!({ "proof": of(KEY), "other": of(OTHER_KEY), "real": of(REAL_KEY) })
}

/// Starts a Harbor and waits until it says these words. Gives what comes after them in that line.
pub(crate) async fn begun(harbor: &mut Command, says: &str) -> Result<(Child, String)> {
    let mut said = listens(harbor)?;
    let child = harbor.stdout(Stdio::null()).spawn().context("Harbor did not start")?;
    // Only the child still holds the end it writes to, so its end is heard.
    harbor.stderr(Stdio::null());
    let mut before = Vec::new();
    let after = loop {
        let line = tokio::time::timeout(Duration::from_secs(180), said.recv()).await.context("Harbor did not start in time")?;
        let Some(line) = line else { bail!("Harbor stopped while starting: {}", before.join("\n")) };
        if let Some((_, after)) = line.split_once(says) {
            break after.trim().to_string();
        }
        before.push(line);
    };
    Ok((child, after))
}

/// Hears what a program of Harbor's says, line by line, until it ends. All of it is shown when the story fails, and an
/// error is written down beside the name of the story, for errors.py. A program that works goes on when it logs one, so
/// nothing else would tell. The thread belongs to no story's runtime: what is said last is heard as well.
pub(crate) fn listens(harbor: &mut Command) -> Result<tokio::sync::mpsc::UnboundedReceiver<String>> {
    use std::io::{BufRead, Write};
    let (hears, says) = std::io::pipe().context("making a pipe for what Harbor says")?;
    harbor.stderr(says);
    let mut errors = std::fs::File::options().append(true).open(setting("PROOF_ERRORS")?).context("the file for Harbor's errors cannot be written")?;
    let story = story();
    let (tell, told) = tokio::sync::mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name(story.clone())
        .spawn(move || {
            for line in std::io::BufReader::new(hears).lines().map_while(Result::ok) {
                eprintln!("{line}");
                if line.contains("ERROR") && errors.write_all(format!("{story}\t{line}\n").as_bytes()).is_err() {
                    std::process::abort();
                }
                let _ = tell.send(line);
            }
        })
        .context("listening to Harbor")?;
    Ok(told)
}

impl World {
    pub async fn open(members: Vec<Member>) -> Result<Self> {
        Self::begin(members, None).await
    }

    pub(crate) async fn begin(members: Vec<Member>, old: Option<Before>) -> Result<Self> {
        let mut w = Self::made(members, old).await?;
        w.settle_in().await?;
        Ok(w)
    }

    /// The same with an empty database, before anything of Harbor ran.
    pub(crate) async fn made(members: Vec<Member>, old: Option<Before>) -> Result<Self> {
        let lane = LANE.lock().await;
        let clock = Clock::open()?;
        clock.story_begins()?;
        // On AWS the name of the database is part of the program.
        let on_aws = std::env::var("PROOF_PATH").is_ok_and(|p| p == "aws");
        let name = if on_aws { "harbor".to_string() } else { format!("proof_{}", uuid::Uuid::new_v4().simple()) };
        let database = empty_database(&name).await?;
        let rented = if on_aws {
            let server = setting("PROOF_DATABASE")?;
            let port = server.rsplit(':').next().context("PROOF_DATABASE has no port")?;
            sqlx::raw_sql("GRANT CREATE ON SCHEMA public TO harbor_owner").execute(&PgPool::connect(&database).await?).await?;
            Some(Rented(Cloud::open(port, &payment_keys()).await?))
        } else {
            None
        };
        let mut w = Self::at(database, clock, members).await?;
        (w.old, w.rented, w._lane) = (old, rented, Some(lane));
        Ok(w)
    }

    /// A club that is about to be, on a database that is there, with a provider of its own.
    pub(crate) async fn at(database: String, clock: Clock, members: Vec<Member>) -> Result<Self> {
        let (server, name) = database.rsplit_once('/').context("the database has no name")?;
        let (who, place) = server.rsplit_once('@').context("PROOF_DATABASE has no user")?;
        let relay = Arc::new(Relay::open(place.to_string()).await?);
        let relayed = format!("{who}@{}/{name}?sslmode=disable", relay.address);

        let mut c = program(Path::new(&setting("PROOF_PROVIDER")?), &clock.path)?;
        let mut child = c.stdout(Stdio::piped()).spawn().context("the stand-in provider did not start")?;
        let out = child.stdout.take().context("the stand-in provider says nothing")?;
        let url = BufReader::new(out).lines().next_line().await?.context("the stand-in provider gave no address")?;

        let files = tempfile::tempdir()?;
        std::fs::write(files.path().join(KEYS), payment_keys().to_string())?;
        Ok(Self {
            pool: PgPool::connect_lazy(&database)?,
            clock,
            database,
            relay,
            relayed,
            files,
            provider: Program { child, url },
            harbor: Vec::new(),
            older: false,
            proxy: None,
            grumbles: &[],
            looked_after: false,
            begins_by_itself: false,
            doors: Vec::new(),
            installs: None,
            rented: None,
            house: None,
            host: None,
            turn: AtomicUsize::new(0),
            http: reqwest::Client::builder().timeout(Duration::from_secs(90)).build()?,
            keys: Default::default(),
            sessions: tokio::sync::Mutex::default(),
            club: String::new(),
            provider_account: String::new(),
            told: (0..members.len()).map(|n| Told { name: format!("Ada{n}"), shopper: shopper(n), monthly: PRICE, ..Told::default() }).collect(),
            members,
            billed: None,
            previews: HashMap::new(),
            credit_since: HashMap::new(),
            named_left_out: HashMap::new(),
            undecided: HashMap::new(),
            kept: std::sync::Mutex::default(),
            bars: Vec::new(),
            two_runs: Vec::new(),
            old: None,
            own_address: Vec::new(),
            notice_times: 1,
            pages: false,
            rested: false,
            told_all: AtomicBool::new(false),
            answers_wait: AtomicBool::new(false),
            _lane: None,
        })
    }

    pub(crate) async fn settle_in(&mut self) -> Result<()> {
        self.move_in().await.context("bringing the club in")?;
        self.start().await.context("starting Harbor")?;
        self.database_follows().await?;
        self.same_time().await.context("comparing the clocks")?;
        self.invite().await.context("letting the two at the desk in")?;
        // A server of several teams lets none of them use a provider yet.
        if self.house.is_none() {
            self.stores_cards().await.context("storing the cards at the provider")?;
        }
        if self.house.is_none() && !self.knows_no_provider() {
            self.connect().await.context("connecting the provider")?;
        }
        Ok(())
    }

    /// The release from before cannot be connected to Adyen.
    fn knows_no_provider(&self) -> bool {
        self.older && self.proxy.is_none()
    }

    /// The files of a club that Harbor runs from the start.
    pub(crate) fn own_files(&self) -> Vec<(&'static str, String)> {
        let mut people = String::from("id,first_name,last_name,birth_date\n");
        let at = if self.proxy.is_some() { "stripe" } else { "adyen" };
        // Only where somebody leaves, so that every other story can add rows without it.
        let leaving = self.members.iter().any(|m| !m.leaves.is_empty());
        let column = if leaving { "ends_on," } else { "" };
        let mut memberships = format!("id,plan_id,club_id,payer_person_id,state,starts_on,{column}billed_through,amount,currency\n");
        let mut covered = String::from("id,membership_id,person_id\n");
        let mut methods = String::from("id,payer_person_id,club_id,provider,token_ref,payer_ref,kind,label,last_four,is_default,merchant_account\n");
        let mut payments = String::from(
            "id,payer_person_id,club_id,membership_id,paid_on,period_from,period_to,kind,cause,result,amount,currency,provider,payment_ref,merchant_account\n",
        );
        for (n, m) in self.members.iter().enumerate() {
            if m.paid_before {
                payments += &format!("C{n},P{n},C1,M{n},2031-02-01,2031-02-01,2031-02-28,card,recurring,paid,129.00,USD,adyen,FEBRUARY{n},{MERCHANT}\n");
            }
            people += &format!("P{n},Ada{n},Moss,1980-02-03\n");
            let (plan, began, price) = if m.yearly { ("L3", "2030-03-01", crate::files::money(YEAR)) } else { ("L1", "2030-08-01", "129.00".into()) };
            let leaves = if leaving { format!("{},", m.leaves) } else { String::new() };
            memberships += &format!("M{n},{plan},C1,P{n},active,{began},{leaves}{},{price},USD\n", m.billed_through);
            covered += &format!("MP{n},M{n},P{n}\n");
            if !m.method.is_empty() {
                let kind = if m.method == "visa" { "card" } else { "bank" };
                let four = last_four(1, n);
                methods += &format!("T{n},P{n},C1,{at},{},{},{kind},Ending {four},{four},true,{}\n", token(n), shopper(n), m.merchant());
            }
            if m.spare {
                let four = last_four(2, n);
                methods += &format!("S{n},P{n},C1,{at},{},{},card,Ending {four},{four},false,{MERCHANT}\n", spare(n), shopper(n));
            }
        }
        let mut files = vec![
            ("harbor.json", "{ \"format\": \"harbor-import\", \"version\": 1, \"source\": \"old\" }".to_string()),
            ("clubs.csv", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\n".into()),
            ("plans.csv", "id,name,billing_cadence\nL1,One Club,monthly\n".into()),
            ("people.csv", people),
            ("memberships.csv", memberships),
            ("membership_people.csv", covered),
            ("payment_methods.csv", methods),
        ];
        if self.members.iter().any(|m| m.yearly) {
            files[2].1 += "L3,One Club for a year,yearly\n";
        }
        if self.members.iter().any(|m| m.paid_before) {
            files.push(("payments.csv", payments));
        }
        for shared in (0..self.members.len()).filter_map(|n| self.shared_there(n)) {
            files.push(("membership_payers.csv", format!("id,membership_id,person_id,pays,amount,currency\n{}", shared.part)));
            if let Some(bill) = shared.bill {
                let columns = "id,payer_person_id,club_id,membership_id,issued_on,period_from,period_to,amount,open,currency";
                files.push(("invoices.csv", format!("{columns}\n{bill}")));
            }
            if let Some(payment) = shared.payment {
                let columns = "id,payer_person_id,club_id,membership_id,invoice_id,paid_on,period_from,period_to,kind,cause,result,amount,currency";
                files.push(("payments.csv", format!("{columns}\n{payment}")));
            }
        }
        files
    }

    /// Loads a folder with the command line tool.
    pub(crate) async fn bring(&self, files: Vec<(&'static str, String)>) -> Result<()> {
        self.bring_with(files, false).await.map(drop)
    }

    /// The same, and it can replace what was changed in Harbor since. Gives what the tool said.
    pub(crate) async fn bring_with(&self, files: Vec<(&'static str, String)>, overwrite: bool) -> Result<String> {
        let folder = self.files.path().join(format!("bring-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&folder).with_context(|| format!("making {}", folder.display()))?;
        for (file, text) in files {
            std::fs::write(folder.join(file), text).with_context(|| format!("writing {file}"))?;
        }
        let (folder, mut what) = (folder.to_string_lossy(), vec!["import", "run"]);
        what.extend(overwrite.then_some("--overwrite"));
        what.push(&folder);
        self.command(&what).await
    }

    /// Somebody who signed in sends the files of the club from the page, with one more card in them, and loads them.
    pub async fn another_card_is_brought(&self, n: usize) -> Result<()> {
        let mut files = self.own_files();
        let cards = files.iter_mut().find(|(name, _)| *name == "payment_methods.csv").context("there is no file of cards")?;
        let at = if self.proxy.is_some() { "stripe" } else { "adyen" };
        let four = last_four(3, n);
        cards.1 += &format!("N{n},P{n},C1,{at},NEW{n},{},card,Ending {four},{four},false,{}\n", shopper(n), self.members[n].merchant());

        let named: Vec<Value> = files.iter().map(|(name, text)| json!({ "name": name, "size": text.len() })).collect();
        let import = self.at_the_desk("/v1/imports", json!({ "files": named })).await?.done()?;
        for (name, text) in files {
            let to = list(&import["files"]).iter().find(|f| f["name"] == name).map(|f| string(f, "/url")).unwrap_or_default();
            ensure!(to.starts_with("http"), "{name} is to go to {to:?}, and this only sends files to a bucket");
            let said = self.http.put(to).body(text).send().await?;
            ensure!(said.status().is_success(), "the bucket answered {} for {name}", said.status());
        }
        let path = format!("/v1/imports/{}", string(&import, "/id"));
        self.at_the_desk(&format!("{path}/check"), Value::Null).await?.done()?;
        self.import_is(&path, "ready").await?;
        self.at_the_desk(&format!("{path}/load"), json!({})).await?.done()?;
        self.import_is(&path, "done").await?;
        let (there,): (bool,) =
            sqlx::query_as("SELECT EXISTS (SELECT 1 FROM billing.payment_method WHERE token_ref = $1)").bind(format!("NEW{n}")).fetch_one(&self.pool).await?;
        ensure!(there, "the card of the file did not come in, so this story shows nothing: {}", self.get(&format!("{path}/problems")).await?);
        Ok(())
    }

    async fn import_is(&self, path: &str, state: &str) -> Result<()> {
        for _ in 0..600 {
            let now = self.get(path).await?;
            if now["state"] == state {
                return Ok(());
            }
            ensure!(now["state"] != "failed", "the import failed: {now}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("the import did not become {state}: {}", self.get(path).await?)
    }

    /// Whether Harbor says that the system from before charges this club.
    pub async fn is_said_to_be_charged_there(&self) -> Result<bool> {
        let all = self.get(&format!("/v1/run-by?club_id={}", self.club)).await?;
        Ok(list(&all).iter().any(|r| r["area"] == "payments" && r["runner"] == "there"))
    }

    /// The two keys of the other programs. They last a year, so a story that takes longer makes them anew.
    pub async fn makes_its_keys(&mut self) -> Result<()> {
        for n in 0..2 {
            let given = ["people.read", "people.write", "memberships.read", "billing.read", "billing.write", "settings.manage", "imports.run", "schedule.read"];
            let name = format!("Desk {n}");
            let said = self.command(&[&["api-key", name.as_str()][..], &given[..]].concat()).await?;
            self.keys[n] = said.lines().last().context("no key was made")?.trim().to_string();
        }
        Ok(())
    }

    /// Brings the club in, as somebody would at the start.
    async fn move_in(&mut self) -> Result<()> {
        match self.cloud() {
            Some(cloud) => drop(cloud.invoke("migrate", &json!({})).await?),
            None => drop(self.command(&["migrate"]).await?),
        }
        match &self.old {
            Some(old) => self.bring(old.files(self.today()?)).await?,
            None => {
                self.bring(self.own_files()).await?;
                sqlx::query("DELETE FROM platform.run_by").execute(&self.pool).await.context("making the club Harbor's own")?;
            }
        }
        self.makes_its_keys().await?;
        let (club,): (String,) = sqlx::query_as("SELECT id::text FROM platform.club").fetch_one(&self.pool).await.context("looking the club up")?;
        self.club = club;
        for n in 0..self.members.len() {
            let row: (String, String) =
                sqlx::query_as("SELECT a.id::text, p.id::text FROM billing.account a JOIN people.person p ON p.id = a.person_id WHERE p.first_name = $1")
                    .bind(format!("Ada{n}"))
                    .fetch_one(&self.pool)
                    .await
                    .with_context(|| format!("looking up the account of Ada{n}"))?;
            (self.told[n].account, self.told[n].person) = row;
        }
        Ok(())
    }

    pub(crate) fn harbor(&self) -> Result<Command> {
        let which = if self.older { "PROOF_BEFORE" } else { "PROOF_HARBOR" };
        let mut c = program(Path::new(&setting(which)?), &self.clock.path)?;
        if let Some(proxy) = &self.proxy {
            c.env("HTTPS_PROXY", proxy).env("NO_PROXY", "127.0.0.1,localhost").env("SSL_CERT_FILE", setting("PROOF_CA")?);
        }
        // A server of several teams takes none from its own machine.
        if self.house.is_none() {
            c.env("HARBOR_PAYMENT_KEYS", self.files.path().join(KEYS));
        }
        c.env("DATABASE_URL", &self.database).env("HARBOR_FILES", self.files.path().join("files")).env("HARBOR_LISTEN", "127.0.0.1:0").env("NO_COLOR", "1");
        if let Some(n) = self.installs {
            c.env("HARBOR_INSTALL_ID", format!("server-{n}"));
        }
        Ok(c)
    }

    pub fn cloud(&self) -> Option<Arc<Cloud>> {
        self.rented.as_ref().map(|r| r.0.clone())
    }

    /// Lets the queues between Harbor's functions run empty, when there are any. While a story keeps the provider's answers
    /// back one function waits for them, and waiting for that one here would outlast the 40 seconds Harbor gives a provider.
    pub async fn quiet(&self) -> Result<()> {
        if self.answers_wait.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(500)).await;
            return Ok(());
        }
        self.until_nobody_asks().await
    }

    /// The same also while answers are kept back, so until Harbor has given up waiting for them.
    pub async fn until_nobody_asks(&self) -> Result<()> {
        match self.cloud() {
            Some(cloud) => cloud.quiet().await,
            None => Ok(()),
        }
    }

    /// Lets the work go as far as it can without the message that was lost, and calls the month billed.
    pub async fn until_quiet(&mut self, at_least: Duration) -> Result<()> {
        tokio::time::sleep(at_least).await;
        self.quiet().await?;
        self.month_is_billed()
    }

    /// The work of a night, as a clock starts it.
    pub async fn nightly(&self) -> Result<()> {
        if !self.looked_after {
            return self.regular_night().await;
        }
        let (refused, unheard) = (self.is_refused().await?, self.hears_nothing().await?);
        self.regular_night().await?;
        // Nobody is charged there, so Harbor sounds its alarm once a night. The provider may have begun in this very night.
        if self.is_refused().await? {
            causes_between(REFUSED, refused.into(), 1)?;
        }
        let still = self.hears_nothing().await?;
        if unheard || still { causes_between(NO_WORD, (unheard && still).into(), 1) } else { Ok(()) }
    }

    /// Whether the provider took something three days ago and has sent no notice since, which Harbor takes for trouble. Adyen
    /// says nothing of a bank debit that is under way, so there it is trouble after two weeks.
    async fn hears_nothing(&self) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM billing.payment p JOIN billing.provider_account a ON a.id = p.provider_account_id
             WHERE p.provider_ref IS NOT NULL AND p.created_at < now() - interval '3 days'
             AND (a.provider <> 'adyen' OR p.how <> 'bank' OR p.state <> 'pending' OR p.created_at < now() - interval '14 days')
             AND p.created_at > coalesce((SELECT max(received_at) FROM billing.provider_notice WHERE NOT found), '-infinity'))";
        Ok(sqlx::query_scalar(sql).fetch_one(&self.pool).await?)
    }

    /// The provider sends no notice for days in this story, and Harbor sounds its alarm about that. It has to in every night
    /// that begins and ends three days or more after a charge nobody heard about, and may in no other.
    pub fn nobody_sends_word(&mut self) {
        (self.looked_after, self.grumbles) = (true, &[NO_WORD]);
    }

    /// Fails when there was no reason to sound that alarm, since then the story does not show what it says.
    pub async fn was_silent_for_long(&self) -> Result<()> {
        ensure!(self.hears_nothing().await?, "the provider was silent, and there was nothing to sound an alarm about");
        Ok(())
    }

    async fn regular_night(&self) -> Result<()> {
        if self.pages {
            self.pages_are_asked_about().await?;
        }
        match self.cloud() {
            Some(cloud) => {
                cloud.invoke("worker", &json!({ "source": "aws.events" })).await?;
                cloud.quiet().await
            }
            None => {
                self.command(&["tidy"]).await?;
                if self.begins_by_itself { self.servers_work_it_off().await } else { Ok(()) }
            }
        }
    }

    /// Runs a Harbor command to its end and gives what it printed.
    pub async fn command(&self, arguments: &[&str]) -> Result<String> {
        let mut asked = self.harbor()?;
        let ended = tokio::time::timeout(COMMAND_LIMIT, asked.args(arguments).output()).await;
        let out = ended.with_context(|| format!("harbor {} hung", arguments[0]))?.with_context(|| format!("running harbor {}", arguments[0]))?;
        let said = String::from_utf8_lossy(&out.stderr);
        ensure!(out.status.success(), "harbor {} ended with {}: {said}{}", arguments[0], out.status, String::from_utf8_lossy(&out.stdout));
        // A job that fails is only logged, and then the story would go on without it.
        for line in said.lines().filter(|l| l.contains("ERROR")) {
            ensure!(self.grumbles.iter().any(|g| line.contains(g)), "harbor {} said: {said}", arguments[0]);
            writes_down("PROOF_ERRORS", line)?;
        }
        Ok(String::from_utf8(out.stdout)?)
    }

    /// Two of them on one database, as behind a load balancer.
    pub async fn start(&mut self) -> Result<()> {
        if let Some(Rented(cloud)) = &self.rented {
            cloud.on();
            self.doors = vec![cloud.door.clone()];
            return Ok(());
        }
        if let Some(house) = &self.house {
            house.open().await?;
            self.doors = vec![house.door()];
            return Ok(());
        }
        self.doors.clear();
        for _ in 0..2 {
            self.start_one().await?;
        }
        Ok(())
    }

    pub(crate) async fn start_one(&mut self) -> Result<()> {
        let (child, url) = begun(self.harbor()?.arg("serve").env("DATABASE_URL", &self.relayed), "running at ").await?;
        self.doors.push(url.clone());
        self.harbor.push(Program { child, url });
        Ok(())
    }

    /// Ends every Harbor at once, as a power cut would.
    pub async fn power_cut(&mut self) -> Result<()> {
        if let Some(cloud) = self.cloud() {
            cloud.off().await;
        }
        if let Some(house) = &self.house {
            house.shut().await?;
        }
        for mut h in self.harbor.drain(..) {
            h.child.kill().await?;
        }
        self.relay.on();
        Ok(())
    }

    /// Whatever looks after the servers tells them to stop, and ends the ones that still run after this time. Gives how
    /// many those were.
    pub async fn servers_are_stopped(&mut self, within: Duration) -> Result<usize> {
        ensure!(!self.harbor.is_empty(), "no server runs, so this story shows nothing");
        for h in &self.harbor {
            let pid = h.child.id().context("a server had ended by itself")?.to_string();
            let told = tokio::process::Command::new("kill").args(["-TERM", &pid]).status().await?;
            ensure!(told.success(), "a server could not be told to stop");
        }
        let until = tokio::time::Instant::now() + within;
        let mut cut_off = 0;
        for mut h in self.harbor.drain(..) {
            match tokio::time::timeout_at(until, h.child.wait()).await {
                Ok(ended) => ensure!(ended?.success(), "a server that was told to stop ended with a fault"),
                Err(_) => {
                    h.child.kill().await?;
                    cut_off += 1;
                }
            }
        }
        self.relay.on();
        Ok(cut_off)
    }

    /// Nothing of Harbor runs for some days, and then it is started again.
    pub async fn is_down_for(&mut self, days: i64) -> Result<()> {
        self.power_cut().await?;
        self.clock.set(self.clock.shift()? + days * 86_400)?;
        self.start().await
    }

    /// How often Harbor told other programs this about a payment.
    pub async fn told_others(&self, kind: &str, payment: &str) -> Result<i64> {
        let (times,): (i64,) = sqlx::query_as("SELECT count(*) FROM platform.outbox_event WHERE type = $1 AND subject_id = $2::uuid")
            .bind(kind)
            .bind(payment)
            .fetch_one(&self.pool)
            .await?;
        Ok(times)
    }

    /// Bills this month while the power goes at one of the statements, starts Harbor again and
    /// lets it go on. Gives false when the work was done before it came to that statement.
    pub async fn bill_through_a_power_cut(&mut self, cut: Cut) -> Result<bool> {
        let run = self.preview().await?;
        let path = format!("/v1/billing/runs/{run}");
        let version = number(&self.get(&path).await?, "/version");
        self.signed_in(0).await?;
        self.relay.cut(Some(cut));
        let press = async {
            // The answer may be lost with everything else, and somebody would then look and press again.
            let _ = self.post_version(FINANCE, "POST", &path, version, json!({ "action": "start" })).await;
            self.stands_still(&run).await
        };
        let off = tokio::select! {
            off = self.relay.went_off(Duration::from_secs(90)) => off,
            done = press => {
                done?;
                false
            }
        };
        self.power_cut().await?;
        self.start().await?;
        if self.get(&path).await?["state"] == "ready" {
            self.act(&run, json!({ "action": "start" })).await?;
        }
        // Harbor leaves a charge alone for ten minutes, since its answer may be on its way. Then
        // the regular work asks what became of it.
        self.asked_everybody(&run, false).await?;
        self.minutes(11)?;
        self.nightly().await?;
        self.finished(&run).await?;
        Ok(off)
    }

    /// How many statements billing this month takes.
    pub async fn statements_to_bill(&mut self) -> Result<u64> {
        let run = self.preview().await?;
        self.signed_in(0).await?;
        let before = self.relay.statements();
        self.act(&run, json!({ "action": "start" })).await?;
        self.stands_still(&run).await?;
        let all = self.relay.statements() - before;
        self.finished(&run).await?;
        println!("Billing took {all} statements, and {} with the questions and the notices after it.", self.relay.statements() - before);
        Ok(all)
    }

    /// Waits until a run has come to its end. It asks the database past the relay, since a question to Harbor would be counted
    /// as a part of the billing, and a slow machine asks more of them.
    async fn stands_still(&self, run: &str) -> Result<()> {
        for _ in 0..600 {
            let state: String = sqlx::query_scalar("SELECT state::text FROM billing.run WHERE id = $1::uuid").bind(run).fetch_one(&self.pool).await?;
            ensure!(state != "failed", "the run failed");
            if state == "done" || self.looked_after && state == "paused" {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(anyhow!("the run did not come to its end in a minute"))
    }

    /// Everything that reads the time has to read the same one, or no result means anything.
    /// Waits until the database has the story's time. On a Mac it reads the clock file through another system, which
    /// may see a change late, and whatever is judged before that is judged on the wrong day.
    pub async fn database_follows(&self) -> Result<()> {
        let mut off = 0;
        for _ in 0..600 {
            let (at,): (DateTime<Utc>,) = sqlx::query_as("SELECT clock_timestamp()").fetch_one(&self.pool).await.context("asking the database for the time")?;
            off = (at - self.clock.now()?).num_seconds().abs();
            if off < 60 {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("the database is still {off} seconds away from the story's clock after a minute, so nothing here can be believed")
    }

    async fn same_time(&self) -> Result<()> {
        let expected = self.clock.now()?;
        ensure!(expected - Utc::now() > TimeDelta::days(300), "the clock was not moved");
        let near = |who: &str, at: DateTime<Utc>| {
            let off = (at - expected).num_seconds().abs();
            ensure!(off < 60, "{who} is {off} seconds away from the story's clock, so nothing here can be believed");
            Ok(())
        };
        let (at,): (DateTime<Utc>,) = sqlx::query_as("SELECT clock_timestamp()").fetch_one(&self.pool).await.context("asking the database for the time")?;
        near("the database", at)?;
        for (who, url) in
            self.harbor.iter().map(|h| ("Harbor", format!("{}/v1/health", h.url))).chain([("the provider", format!("{}/bank/book", self.provider.url))])
        {
            let said = self.http.get(url).send().await.with_context(|| format!("asking {who} for the time"))?;
            let date = said.headers().get("date").and_then(|d| d.to_str().ok()).with_context(|| format!("{who} does not say the time"))?;
            near(who, DateTime::parse_from_rfc2822(date)?.into())?;
        }
        // The nightly work is another start of the program. Its example files are dated by its own clock.
        let example = self.files.path().join("example");
        self.command(&["import", "example", &example.to_string_lossy()]).await?;
        let (mut dated, mut folders) = (String::new(), vec![example]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).with_context(|| format!("listing {}", folder.display()))? {
                let path = entry?.path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    dated += &String::from_utf8_lossy(&std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?);
                }
            }
        }
        ensure!(dated.contains(&expected.format("%Y").to_string()), "the Harbor command does not follow the story's clock");
        Ok(())
    }

    async fn stores_cards(&self) -> Result<()> {
        for (n, m) in self.members.clone().into_iter().enumerate().filter(|(_, m)| !m.method.is_empty()) {
            self.bank(Event::Store(Stored {
                merchant: m.merchant().into(),
                shopper: shopper(n),
                token: token(n),
                method: m.method,
                last_four: last_four(1, n),
            }))
            .await?;
            if m.spare {
                self.bank(Event::Store(Stored {
                    merchant: MERCHANT.into(),
                    shopper: shopper(n),
                    token: spare(n),
                    method: "visa".into(),
                    last_four: last_four(2, n),
                }))
                .await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn connect(&mut self) -> Result<()> {
        let set = self.post_as(FINANCE, &format!("/v1/clubs/{}/billing", self.club), self.provider_part()).await?.done()?;
        self.provider_account = list(&set["providers"]).iter().find(|p| p["state"] == "on").map(|p| string(p, "/id")).context("no provider is on")?;
        Ok(())
    }

    /// The provider as it is written into a club's settings.
    pub(crate) fn provider_part(&self) -> Value {
        self.provider_part_at(Account::First)
    }

    pub(crate) fn provider_part_at(&self, account: Account) -> Value {
        let (merchant, key_name) = match account {
            Account::First => (MERCHANT, "proof"),
            Account::OtherMerchant => (ELSEWHERE, "proof"),
            Account::OtherCompany => (OTHERS, "other"),
            Account::OtherEnvironment => (MERCHANT, "real"),
        };
        if self.proxy.is_some() {
            return json!({ "provider": { "provider": "stripe", "key_name": key_name, "settings": {}, "on": true } });
        }
        let mut settings = json!({ "merchant_account": merchant, "environment": "test", "test_host": self.provider.url });
        if matches!(account, Account::OtherEnvironment) {
            settings["environment"] = "live".into();
            settings["live_prefix"] = "tidewater".into();
            settings["test_host"] = format!("{}/live", self.provider.url).into();
        }
        json!({ "provider": { "provider": "adyen", "key_name": key_name, "settings": settings, "on": true } })
    }

    /// Staff write something else into the club's account at the provider. Everybody's card is known there too,
    /// as when the provider copied them. False when Harbor does not let them.
    pub async fn changes_account(&self, to: Account) -> Result<bool> {
        let live = format!("{LIVE}{REAL_KEY}");
        let stripe = self.proxy.is_some();
        for (key, merchant) in [(OTHER_KEY, OTHERS), (if stripe { REAL_KEY } else { live.as_str() }, if stripe { REAL } else { MERCHANT })] {
            self.bank(Event::Company { key: key.into(), merchant: merchant.into() }).await?;
        }
        for (n, m) in self.members.iter().enumerate().filter(|(_, m)| !m.method.is_empty()) {
            for merchant in [ELSEWHERE, OTHERS, REAL] {
                let last_four = last_four(1, n);
                self.bank(Event::Store(Stored { merchant: merchant.into(), shopper: shopper(n), token: token(n), method: m.method.clone(), last_four }))
                    .await?;
            }
        }
        let mut part = self.provider_part_at(to);
        part["provider"]["id"] = self.provider_account.clone().into();
        self.post_as(FINANCE, &format!("/v1/clubs/{}/billing", self.club), part).await?.went()
    }

    // ------------------------------------------------------------- the desk

    /// The beginning of a request at one of the doors.
    pub(crate) fn ask(&self, door: usize, method: &str, path: &str) -> Result<reqwest::RequestBuilder> {
        let r = self.http.request(method.parse()?, format!("{}{path}", self.doors[door]));
        Ok(match &self.host {
            Some(host) => r.header("host", host),
            None => r,
        })
    }

    /// Sends a request to one Harbor and then the other. `who` is one of the two keys, `FINANCE` or `MANAGER`.
    pub(crate) async fn send(&self, who: usize, method: &str, path: &str, headers: &[(&str, String)], body: Option<Value>) -> Result<Reply> {
        let at = self.turn.fetch_add(1, Ordering::Relaxed) % self.doors.len();
        let mut r = self.ask(at, method, path)?;
        r = match self.keys.get(who) {
            Some(key) => r.header("x-api-key", key),
            None => r.header("cookie", self.signed_in(who - FINANCE).await?).header("x-harbor-request", "1"),
        };
        for (name, value) in headers {
            r = r.header(*name, value);
        }
        if let Some(body) = body {
            r = r.json(&body);
        }
        let _asked = Asked::new(format!("{method} {path}"));
        let said = r.send().await.with_context(|| format!("{method} {path}"))?;
        let status = said.status().as_u16();
        Ok(Reply { to: format!("{method} {path}"), status, body: serde_json::from_slice(&said.bytes().await?).unwrap_or(Value::Null) })
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.send(0, "GET", path, &[], None).await?.done()
    }

    pub(crate) fn fresh_key() -> (&'static str, String) {
        ("idempotency-key", uuid::Uuid::new_v4().to_string())
    }

    pub async fn post(&self, path: &str, body: Value) -> Result<Reply> {
        self.post_as(0, path, body).await
    }

    /// What takes somebody who signed in, such as charging a card on file or changing what a payer owes.
    pub async fn at_the_desk(&self, path: &str, body: Value) -> Result<Reply> {
        self.post_as(FINANCE, path, body).await
    }

    pub async fn post_as(&self, who: usize, path: &str, body: Value) -> Result<Reply> {
        let said = self.send(who, "POST", path, &[Self::fresh_key()], Some(body)).await?;
        // A story would take this for one of Harbor's answers about the money, and go on without what it is about.
        ensure!(who >= FINANCE || said.status != 403, "a key may not do this, so the story shows nothing: {} was answered {}", said.to, said.body);
        self.quiet().await?;
        Ok(said)
    }

    /// The same from a page that never sends the key of its press.
    pub async fn post_without_key(&self, path: &str, body: Value) -> Result<Reply> {
        self.send(FINANCE, "POST", path, &[], Some(body)).await
    }

    pub(crate) async fn post_version(&self, who: usize, method: &str, path: &str, version: i64, body: Value) -> Result<Reply> {
        self.send(who, method, path, &[Self::fresh_key(), ("if-match", format!("\"{version}\""))], Some(body)).await
    }

    pub fn account(&self, n: usize) -> &str {
        &self.told[n].account
    }

    pub fn shopper(&self, n: usize) -> String {
        self.told[n].shopper.clone()
    }

    /// Staff take cash. When Harbor says no, the money goes back over the counter.
    pub async fn cash(&mut self, n: usize, amount: i64) -> Result<bool> {
        let went = self.post("/v1/payments", json!({ "account_id": self.account(n), "amount_minor": amount, "how": "cash" })).await?.went()?;
        self.told[n].hand_in += if went { amount } else { 0 };
        Ok(went)
    }

    /// A program that sends no key presses the button and gets no answer it understands, so it
    /// presses again. Gives how often Harbor did it.
    pub async fn charge_twice_without_a_key(&self, n: usize, amount: i64) -> Result<usize> {
        let body = json!({ "account_id": self.account(n), "amount_minor": amount, "how": "stored" });
        let mut went = 0;
        for _ in 0..2 {
            went += usize::from(self.post_without_key("/v1/payments", body.clone()).await?.went()?);
        }
        Ok(went)
    }

    pub(crate) async fn change_method(&self, n: usize, four: &str, action: &str) -> Result<bool> {
        let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
        let id = list(&account["methods"]).iter().find(|m| string(m, "/label").ends_with(four)).map(|m| string(m, "/id"));
        let id = id.with_context(|| format!("{} has nothing ending {four}", self.told[n].name))?;
        self.at_the_desk(&format!("/v1/billing/methods/{id}"), json!({ "action": action })).await?.went()
    }

    /// Takes the usual card away and chooses no other.
    pub async fn remove_card(&mut self, n: usize) -> Result<()> {
        ensure!(self.change_method(n, &last_four(1, n), "remove").await?, "the card could not be removed");
        self.bar(n, "the card was removed")
    }

    /// While nobody knows how a charge of it ended, staff cannot take a card away. Nothing about it changes.
    pub async fn staff_may_not_remove_card(&self, n: usize) -> Result<()> {
        let path = format!("/v1/billing/accounts/{}", self.account(n));
        let before = self.get(&path).await?["methods"].clone();
        let card = list(&before).iter().find(|m| string(m, "/label").ends_with(&last_four(1, n))).context("the card is not there")?;
        let said = self.at_the_desk(&format!("/v1/billing/methods/{}", string(card, "/id")), json!({ "action": "remove" })).await?;
        let why = said.body.to_string();
        ensure!(said.status == 409 && why.contains("still on its way"), "a card with an open charge could be removed: {} {why}", said.status);
        let after = self.get(&path).await?["methods"].clone();
        ensure!(after == before, "Harbor said no and changed something: {before} and then {after}");
        Ok(())
    }

    /// The provider says that the card is not stored there any more, whatever is open.
    pub async fn card_is_gone(&mut self, n: usize) -> Result<()> {
        self.bank(Event::StoredIsGone { token: token(n) }).await?;
        self.deliver().await?;
        let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
        let still = list(&account["methods"]).iter().any(|m| string(m, "/label").ends_with(&last_four(1, n)));
        ensure!(!still, "the provider said that the card is gone, and Harbor keeps it: {}", account["methods"]);
        Ok(())
    }

    /// Somebody bills a member for something that is no membership. Gives the bill.
    pub async fn rents_a_locker(&mut self, n: usize, amount: i64) -> Result<String> {
        let bill = json!({ "account_id": self.account(n), "lines": [{ "description": "Locker", "amount_minor": amount }] });
        let bill = self.at_the_desk("/v1/invoices", bill).await?.done()?;
        self.told[n].owed_besides += amount;
        Ok(string(&bill, "/id"))
    }

    pub async fn use_spare_card(&self, n: usize) -> Result<bool> {
        self.change_method(n, &last_four(2, n), "use").await
    }

    /// The member types a new card in on Harbor's page, and it becomes the usual one.
    pub async fn new_card(&self, n: usize) -> Result<()> {
        self.open_page(self.account(n), "card").await?;
        self.bank(Event::StoredOnPage { token: spare(n), method: "visa".into(), last_four: last_four(2, n) }).await?;
        self.deliver().await?;
        let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
        let usual = list(&account["methods"]).iter().find(|m| m["is_default"] == true).map(|m| string(m, "/label")).unwrap_or_default();
        ensure!(usual.ends_with(&last_four(2, n)), "the new card is not what they pay with: {account}");
        Ok(())
    }

    /// What the page Owed shows about a member.
    pub async fn debt(&self, n: usize) -> Result<Value> {
        let page = self.get(&format!("/v1/billing/debts?club_id={}&limit=200", self.club)).await?;
        let theirs = list(&page["debts"]).iter().find(|d| d["account_id"] == self.account(n)).cloned();
        theirs.with_context(|| format!("nobody is told that {} owes anything", self.told[n].name))
    }

    /// Nobody is told that a member is late, and they are let in.
    pub async fn has_no_debt(&self, n: usize) -> Result<bool> {
        let page = self.get(&format!("/v1/billing/debts?club_id={}&limit=200", self.club)).await?;
        let mut theirs = list(&page["debts"]).iter().filter(|d| d["account_id"] == self.account(n));
        Ok(theirs.all(|d| d["id"].is_null() && d["blocked_since"].is_null()))
    }

    /// Another member pays a part of a membership from the first month on that is not billed yet.
    pub async fn split(&mut self, n: usize, other: usize, amount: i64) -> Result<()> {
        let (membership,): (String,) =
            sqlx::query_as("SELECT id::text FROM memberships.membership WHERE account_id = $1::uuid").bind(self.account(n)).fetch_one(&self.pool).await?;
        let first = match self.billed {
            Some(through) => through + Days::new(1),
            None => self.today()?.format("%Y-%m-01").to_string().parse::<NaiveDate>()?,
        };
        let body = json!({ "membership_id": membership, "person_id": self.told[other].person, "amount_minor": amount, "starts_on": first });
        self.post_as(FINANCE, "/v1/billing/splits", body).await?.done()?;
        // Months that are billed already had another price for both.
        let begins: NaiveDate = "2031-03-01".parse()?;
        let before = self.billed.map_or(0, |through| plain::months(amount, begins, through));
        self.told[n].owed_besides += before;
        self.told[other].owed_besides -= before;
        self.told[n].monthly -= amount;
        self.told[other].monthly += amount;
        Ok(())
    }

    /// Gives back all that is left of a payment. The member owes that much less, unless `still_owed`.
    pub async fn refund(&mut self, n: usize, payment: &str, still_owed: bool) -> Result<bool> {
        let body = json!({ "reason": "Asked at the desk", "owes_less": !still_owed });
        let went = self.post_as(FINANCE, &format!("/v1/payments/{payment}/refunds"), body).await?.went()?;
        if went && !still_owed {
            self.told[n].forgiven = self.told[n].monthly.max(self.told[n].forgiven);
        }
        Ok(went)
    }

    /// Gives a payment back in full that was for no membership, and what it was for is not owed any more.
    pub async fn gives_back(&mut self, n: usize, payment: &str, amount: i64) -> Result<()> {
        let body = json!({ "reason": "They never had the key", "owes_less": true });
        self.post_as(FINANCE, &format!("/v1/payments/{payment}/refunds"), body).await?.done()?;
        self.told[n].forgiven += amount;
        Ok(())
    }

    /// How the latest refund of a member stands in Harbor.
    pub async fn last_refund_is(&self, n: usize) -> Result<String> {
        let sql = "SELECT r.state FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.account_id = $1::uuid ORDER BY r.created_at DESC LIMIT 1";
        Ok(sqlx::query_scalar(sql).bind(self.account(n)).fetch_one(&self.pool).await?)
    }

    /// Takes a whole bill off again.
    pub async fn credit_note(&mut self, n: usize, invoice: &str) -> Result<()> {
        self.post_as(FINANCE, &format!("/v1/invoices/{invoice}/credit"), json!({ "reason": "Agreed with the manager" })).await?.done()?;
        self.told[n].forgiven += self.told[n].monthly;
        Ok(())
    }

    /// Takes a bill off again that is for no membership, such as a locker.
    pub async fn credit_locker(&mut self, n: usize, invoice: &str, amount: i64) -> Result<()> {
        self.post_as(FINANCE, &format!("/v1/invoices/{invoice}/credit"), json!({ "reason": "Agreed with the manager" })).await?.done()?;
        self.told[n].owed_besides -= amount;
        Ok(())
    }

    pub async fn pays_by_invoice(&mut self, n: usize) -> Result<()> {
        let path = format!("/v1/billing/accounts/{}", self.account(n));
        let version = number(&self.get(&path).await?, "/version");
        self.post_version(FINANCE, "PATCH", &path, version, json!({ "collect": "invoice", "terms_days": 14, "po_number": null })).await?.done()?;
        self.bar(n, "they pay by invoice from now on")
    }

    /// Sells a gift card on the member's bill and gives its code and the bill.
    pub async fn sell_gift_card(&mut self, n: usize, amount: i64) -> Result<(String, String)> {
        let card = self.at_the_desk("/v1/billing/gift-cards", json!({ "account_id": self.account(n), "amount_minor": amount, "how": "bill" })).await?.done()?;
        self.told[n].owed_besides += amount;
        self.told[n].gifts_bought += amount;
        let (bill,): (String,) =
            sqlx::query_as("SELECT invoice_id::text FROM billing.gift_card WHERE id = $1::uuid").bind(string(&card, "/id")).fetch_one(&self.pool).await?;
        Ok((string(&card, "/code"), bill))
    }

    /// All that is on it, and whoever does it means that also when less is owed.
    pub async fn use_gift_card(&mut self, n: usize, bought_by: usize, code: &str, amount: i64) -> Result<()> {
        self.at_the_desk(&format!("/v1/billing/accounts/{}/gift-card", self.account(n)), json!({ "code": code, "more_than_owed": true })).await?.done()?;
        self.told[n].gifts_used += amount;
        self.told[bought_by].gifts_spent += amount;
        Ok(())
    }

    /// One of the two at the desk uses a gift card for somebody. `also` can say how much of it, and that more is meant than is owed.
    pub async fn presses_gift_card(&self, who: usize, n: usize, code: &str, also: Value) -> Result<Reply> {
        let mut body = json!({ "code": code });
        for (name, value) in also.as_object().into_iter().flatten() {
            body[name] = value.clone();
        }
        self.post_as(who, &format!("/v1/billing/accounts/{}/gift-card", self.account(n)), body).await
    }

    /// That press went through. So much was used, and so much is left on the card.
    pub fn gift_card_went(&mut self, said: &Reply, n: usize, bought_by: usize, (used, left): (i64, i64)) -> Result<()> {
        ensure!(said.status == 200, "a gift card was not taken: {} {}", said.status, said.body);
        let told = (number(&said.body, "/used_minor"), number(&said.body, "/left_minor"));
        ensure!(told == (used, left), "{used} of a gift card is to be used and {left} to stay on it, and Harbor says {told:?}");
        self.told[n].gifts_used += used;
        self.told[bought_by].gifts_spent += used;
        Ok(())
    }

    /// A person said yes to more than is owed, that press went through, and so much of it is to be credit.
    pub fn gift_card_went_as_credit(&mut self, said: &Reply, n: usize, bought_by: usize, taken: (i64, i64), credit: i64) -> Result<()> {
        self.gift_card_went(said, n, bought_by, taken)?;
        self.told[n].gifts_as_credit += credit;
        Ok(())
    }

    /// Gives the price of a gift card back, after which its buyer has bought none.
    pub async fn refund_gift_card(&mut self, n: usize, payment: &str, amount: i64) -> Result<bool> {
        let went =
            self.post_as(FINANCE, &format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Changed their mind", "owes_less": true })).await?.went()?;
        if went {
            self.told[n].owed_besides -= amount;
            self.told[n].gifts_bought -= amount;
        }
        Ok(went)
    }

    /// Charges the stored method for a bill, as staff do with one press.
    pub async fn charge(&self, n: usize, amount: i64, invoice: Option<&str>) -> Result<Reply> {
        self.at_the_desk("/v1/payments", json!({ "account_id": self.account(n), "amount_minor": amount, "how": "stored", "invoice_id": invoice })).await
    }

    /// The same, and only the answer to whoever pressed the button is waited for.
    pub async fn press_to_charge(&self, n: usize, amount: i64, invoice: Option<&str>) -> Result<Reply> {
        let what = json!({ "account_id": self.account(n), "amount_minor": amount, "how": "stored", "invoice_id": invoice });
        self.send(FINANCE, "POST", "/v1/payments", &[Self::fresh_key()], Some(what)).await
    }

    /// How many requests to charge each card came to the provider, repeated ones as well.
    pub async fn requests_to_charge(&self) -> Result<HashMap<String, u32>> {
        Ok(self.http.get(format!("{}/bank/asked", self.provider.url)).send().await?.json().await?)
    }

    /// The same under this key, with more in the request or something else than usual.
    pub async fn charge_also(&self, n: usize, amount: i64, key: &str, also: Value) -> Result<Reply> {
        let mut body = json!({ "account_id": self.account(n), "amount_minor": amount, "how": "stored" });
        body.as_object_mut().context("no request")?.extend(also.as_object().context("nothing to add")?.clone());
        let said = self.send(FINANCE, "POST", "/v1/payments", &[("idempotency-key", key.into())], Some(body)).await?;
        self.quiet().await?;
        Ok(said)
    }

    /// Staff take cash for one bill, and say that they know of a charge without an answer. Gives what they are told.
    pub async fn cash_all_the_same(&mut self, n: usize, amount: i64, bill: &str) -> Result<Value> {
        let also = json!({ "how": "cash", "invoice_id": bill, "even_if_open": true });
        let said = self.charge_also(n, amount, &Self::fresh_key().1, also).await?.done()?;
        self.told[n].hand_in += amount;
        Ok(said)
    }

    /// Puts a card reader on the desk and gives Harbor's id of it.
    pub async fn add_reader(&self, device: &str) -> Result<String> {
        let body = json!({ "provider_account_id": self.provider_account, "device": device, "name": format!("Desk {device}") });
        Ok(string(&self.post_as(FINANCE, &format!("/v1/clubs/{}/terminals", self.club), body).await?.done()?, "/id"))
    }

    /// What happens at a reader when it is next asked.
    pub async fn at_reader(&self, device: &str, what: Vec<AtReader>) -> Result<()> {
        self.bank(Event::AtReader { device: device.into(), what }).await
    }

    /// Staff send an amount to a card reader for a member.
    pub async fn pay_at_reader(&self, reader: &str, n: usize, amount: i64) -> Result<Reply> {
        let mut said = self
            .at_the_desk(&format!("/v1/terminals/{reader}/payments"), json!({ "account_id": self.account(n), "amount_minor": amount, "invoice_id": null }))
            .await?;
        if self.rented.is_some() && said.went()? {
            // The reader was asked by way of a queue, so how it went is known only now.
            said.body = self.get(&format!("/v1/payments/{}", string(&said.body, "/id"))).await?;
        }
        Ok(said)
    }

    pub fn minutes(&self, minutes: i64) -> Result<()> {
        self.clock.set(self.clock.shift()? + minutes * 60)
    }

    /// The clock ran ahead when the provider was asked, and was set right since. Gives how many marks of a question have
    /// a later time than it is.
    pub fn questions_were_asked_ahead(&self, by: TimeDelta) -> Result<usize> {
        if let Some(cloud) = self.cloud() {
            return Ok(cloud.date_later("payments/asking/", by));
        }
        let (mut dated, mut folders) = (0, vec![self.files.path().join("files/payments/asking")]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).with_context(|| format!("listing {}", folder.display()))? {
                let path = entry?.path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let at = std::fs::metadata(&path)?.modified()? + by.to_std()?;
                    std::fs::File::options().write(true).open(&path)?.set_modified(at)?;
                    dated += 1;
                }
            }
        }
        Ok(dated)
    }

    /// From now on every file that Harbor writes stays open so much longer.
    pub fn files_stay_open(&self, millis: i64) -> Result<()> {
        self.clock.files_stay_open(millis)
    }

    /// The files on the disk of a server that were begun and are not in their place yet.
    pub fn begun_files(&self) -> Result<Vec<String>> {
        let (mut begun, mut folders) = (Vec::new(), vec![self.files.path().join("files")]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).with_context(|| format!("listing {}", folder.display()))? {
                let path = entry?.path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) {
                    begun.push(path.display().to_string());
                }
            }
        }
        Ok(begun)
    }

    /// The email a server keeps as files: what it is, its state and why, and whether its file is there, whole.
    pub async fn kept_mail(&self) -> Result<Vec<(String, String, bool)>> {
        let all: Vec<(String, String, String, Option<String>)> =
            sqlx::query_as("SELECT id::text, kind, state, why FROM messages.message WHERE state <> 'not_sent' ORDER BY id").fetch_all(&self.pool).await?;
        let whole = |id: &str| {
            let file = std::fs::read(self.files.path().join(format!("files/outbox/{id}.json")));
            file.is_ok_and(|bytes| serde_json::from_slice::<Value>(&bytes).is_ok())
        };
        Ok(all.into_iter().map(|(id, kind, state, why)| (kind, format!("{state} {}", why.unwrap_or_default()), whole(&id))).collect())
    }

    /// Email is stored on its way out, and the store says that it was not. On AWS it is on its way to the function that
    /// sends it, and on a server it is in its folder already when the disk fails.
    pub async fn mail_is_stored_without_a_clear_answer(&self, so: bool) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        if let Some(cloud) = self.cloud() {
            // The outbox is only on a server, so somebody set up another way out. The names of messages begin with a number.
            let way = "INSERT INTO messages.adapter (id, name, kind, channel, settings, links_by)
                 VALUES (gen_random_uuid(), 'Email', 'ses', 'email', '{\"from\": \"club@example.com\"}', '{\"kind\": \"system\", \"name\": \"Harbor\"}')";
            if so {
                sqlx::query(way).execute(&self.pool).await?;
            }
            cloud.is_unclear_about(if so { "outgoing/0" } else { "" });
            return Ok(());
        }
        let place = self.files.path().join("files/outbox");
        std::fs::create_dir_all(&place)?;
        // A file still gets its name in there, and whoever wants to open the folder to be sure of that cannot.
        std::fs::set_permissions(&place, std::fs::Permissions::from_mode(if so { 0o300 } else { 0o755 }))?;
        Ok(())
    }

    /// The function on AWS that sends email comes late, or comes now. On a server there is none.
    pub fn mail_is_sent_late(&self, late: bool) -> Result<()> {
        self.cloud().context("there is no such function on a server")?.sends_late(late)
    }

    /// Every time an email about this left: which one, and on a server when its file was written.
    pub async fn mail_that_left(&self, kind: &str) -> Result<Vec<String>> {
        let all: Vec<(String,)> = sqlx::query_as("SELECT id::text FROM messages.message WHERE kind = $1 ORDER BY id").bind(kind).fetch_all(&self.pool).await?;
        let mut left = Vec::new();
        for (id,) in all {
            if let Some(cloud) = self.cloud() {
                left.extend(std::iter::repeat_n(id.clone(), cloud.times_sent(&id)));
            } else if let Ok(file) = std::fs::metadata(self.files.path().join(format!("files/outbox/{id}.json"))) {
                left.push(format!("{id} of {:?}", file.modified()?));
            }
        }
        Ok(left)
    }

    /// Nothing can be written where a server keeps its email, until this is taken away again.
    pub fn no_mail_can_be_written(&self, so: bool) -> Result<()> {
        let (place, aside) = (self.files.path().join("files/outbox"), self.files.path().join("outbox-aside"));
        if so {
            if place.exists() {
                std::fs::rename(&place, &aside)?
            } else {
                std::fs::create_dir_all(&aside)?
            }
            std::fs::write(&place, b"")?;
        } else {
            std::fs::remove_file(&place)?;
            std::fs::rename(&aside, &place)?;
        }
        Ok(())
    }

    /// Makes two records of one person one. The second goes into the first.
    pub async fn merge(&mut self, keep: usize, gone: usize) -> Result<bool> {
        let mut versions = Vec::new();
        for n in [keep, gone] {
            let (version,): (i32,) =
                sqlx::query_as("SELECT version FROM people.person WHERE id = $1::uuid").bind(&self.told[n].person).fetch_one(&self.pool).await?;
            versions.push(i64::from(version));
        }
        let body = json!({ "other_id": self.told[gone].person, "other_version": versions[1], "take": [], "reason": "The same person" });
        self.post_version(FINANCE, "POST", &format!("/v1/people/{}/merge", self.told[keep].person), versions[0], body).await?.went().inspect(|went| {
            if *went {
                self.told[gone].gone_into = Some(keep);
            }
        })
    }

    /// The payments of a member, the oldest first.
    pub async fn payments(&self, n: usize) -> Result<Vec<Value>> {
        let page = self.get(&format!("/v1/payments?account_id={}&limit=200", self.account(n))).await?;
        Ok(list(&page["payments"]).iter().rev().cloned().collect())
    }

    /// The only payment a member has made.
    pub async fn payment(&self, n: usize) -> Result<Value> {
        let all = self.payments(n).await?;
        ensure!(all.len() == 1, "Ada{n} has {} payments", all.len());
        Ok(all[0].clone())
    }

    /// The bill a payment paid.
    pub async fn bill_of(&self, payment: &str) -> Result<String> {
        Ok(string(&self.get(&format!("/v1/payments/{payment}")).await?, "/paid/0/invoice_id"))
    }

    /// What the old system took from a member, as the club's list of old payments shows it.
    pub async fn old_payments(&self, n: usize) -> Result<Vec<Value>> {
        let all = self.get(&format!("/v1/clubs/{}/moving/payments?account_id={}", self.club, self.account(n))).await?;
        Ok(list(&all["payments"]).to_vec())
    }

    /// Somebody at the desk says that an old payment was for no days of a membership.
    pub async fn was_for_something_else(&self, old_payment: &str) -> Result<Reply> {
        self.post_as(FINANCE, &format!("/v1/old-payments/{old_payment}/what-for"), json!({ "days": [], "reason": "A locker" })).await
    }

    /// How many bills each member was ever sent.
    pub async fn bills_sent(&self) -> Result<Vec<i64>> {
        let mut sent = Vec::new();
        for n in 0..self.members.len() {
            let sql = "SELECT count(*) FROM billing.invoice WHERE account_id = $1::uuid AND kind = 'invoice'";
            sent.push(sqlx::query_scalar(sql).bind(self.account(n)).fetch_one(&self.pool).await?);
        }
        Ok(sent)
    }

    /// The oldest bill a member still has to pay.
    pub async fn bill_for(&self, n: usize) -> Result<String> {
        let (id,): (String,) =
            sqlx::query_as("SELECT id::text FROM billing.invoice_standing WHERE account_id = $1::uuid AND open_minor > 0 ORDER BY due_on, id LIMIT 1")
                .bind(self.account(n))
                .fetch_one(&self.pool)
                .await?;
        Ok(id)
    }

    pub async fn ask_again(&self, payment: &str) -> Result<()> {
        self.send(0, "POST", &format!("/v1/payments/{payment}/ask"), &[], None).await?.done()?;
        self.quiet().await
    }

    /// Waits until Harbor is through with asking for a payment by itself. Whoever pressed on a server has an answer after some
    /// seconds, and its last try can come after that.
    pub async fn until_asked_to_the_end(&self, payment: &str) -> Result<()> {
        for _ in 0..1200 {
            let sql = "SELECT count(*), count(*) FILTER (WHERE answered_at IS NULL) FROM billing.provider_ask WHERE subject_id = $1::uuid";
            let (all, open): (i64, i64) = sqlx::query_as(sql).bind(payment).fetch_one(&self.pool).await?;
            ensure!(all > 0, "Harbor never asked for this payment, so this story shows nothing");
            if open == 0 {
                return self.quiet().await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("after two minutes Harbor is still asking for a payment")
    }

    /// Whether Harbor still does not know how a payment ended.
    pub async fn is_open(&self, payment: &str) -> Result<bool> {
        Ok(matches!(string(&self.get(&format!("/v1/payments/{payment}")).await?, "/state").as_str(), "sent" | "unknown"))
    }

    /// Minutes later the regular work asks a reader what became of a payment, and staff press for the
    /// same twice before it answers. Then the reader answers all of them at once.
    pub async fn all_ask_at_once(&self, device: &str, payment: &str) -> Result<()> {
        ensure!(self.is_open(payment).await?, "Harbor knows already how it ended, so this story shows nothing");
        self.bank(Event::ReaderHoldsAnswers { device: device.into(), until: 3 }).await?;
        self.minutes(6)?;
        let by_itself = async { if self.cloud().is_some() { self.regular_work().await } else { Ok(()) } };
        let staff = async {
            let url = format!("{}/bank/questions/{device}", self.provider.url);
            for _ in 0..900 {
                if self.http.get(&url).send().await?.json::<u32>().await? > 0 {
                    return tokio::try_join!(self.ask_again(payment), self.ask_again(payment)).map(drop);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(anyhow!("Harbor did not ask the reader by itself"))
        };
        tokio::try_join!(by_itself, staff)?;
        for _ in 0..200 {
            let (open,): (i64,) =
                sqlx::query_as("SELECT count(*) FROM billing.provider_ask WHERE subject_id = $1::uuid AND what = 'desk_state' AND answered_at IS NULL")
                    .bind(payment)
                    .fetch_one(&self.pool)
                    .await?;
            if open == 0 {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("the reader answered, and Harbor did not record every answer")
    }

    // ------------------------------------------------------------- the provider

    pub async fn bank(&self, event: Event) -> Result<()> {
        if let Event::AnswersWait { on } = event {
            self.answers_wait.store(on, Ordering::Relaxed);
        }
        self.provider_side().bank(event).await
    }

    pub async fn next(&self, n: usize, what: Vec<Next>) -> Result<()> {
        self.bank(Event::Next { token: token(n), what }).await
    }

    /// No request to charge a member arrives at the provider, however often Harbor sends it, or they do again.
    pub async fn charges_are_lost(&self, n: usize, lost: bool) -> Result<()> {
        self.bank(Event::ChargesLost { token: token(n), lost }).await
    }

    /// Requests to charge a member have left Harbor and stand at the provider's door, where nothing is taken yet. Or they are
    /// let in again.
    pub async fn charges_wait(&self, n: usize, on: bool) -> Result<()> {
        self.answers_wait.store(on, Ordering::Relaxed);
        self.bank(Event::ChargesWait { token: token(n), on }).await
    }

    /// Waits until one stands there.
    pub async fn until_one_stands_at_the_door(&self, n: usize) -> Result<()> {
        self.comes_to_the_door(&token(n)).await
    }

    pub(crate) async fn comes_to_the_door(&self, token: &str) -> Result<()> {
        for _ in 0..600 {
            let there: HashMap<String, u32> = self.http.get(format!("{}/bank/door", self.provider.url)).send().await?.json().await?;
            if there.get(token).is_some_and(|came| *came > 0) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("no request came to the provider's door, so this story shows nothing")
    }

    /// From now on nobody hears from the provider about charges of a member, however often and in whatever way Harbor asks.
    /// The next request `arrives` and is done all the same, or it does not.
    pub async fn goes_silent(&self, n: usize, arrives: bool) -> Result<()> {
        self.bank(Event::Silent { token: token(n), arrives }).await
    }

    pub async fn speaks(&self, n: usize) -> Result<()> {
        self.bank(Event::Speaks { token: token(n) }).await
    }

    /// The provider alone, for something that goes on there while Harbor is being asked.
    pub fn provider_side(&self) -> ProviderSide {
        ProviderSide { http: self.http.clone(), url: self.provider.url.clone() }
    }

    pub async fn book(&self) -> Result<Book> {
        Ok(self.http.get(format!("{}/bank/book", self.provider.url)).send().await?.json().await?)
    }

    /// From now on the provider sends each notice this often.
    pub fn notices_come(&mut self, times: u32) {
        self.notice_times = times;
    }

    /// The provider sends the notices that wait.
    pub async fn deliver(&self) -> Result<Vec<Delivered>> {
        self.deliver_in_order(false).await
    }

    /// All of them in the same moment.
    pub async fn deliver_together(&self) -> Result<Vec<Delivered>> {
        let sent = self.send_as(Order::Together, None).await?;
        self.quiet().await?;
        Ok(sent)
    }

    /// The same, the newest first.
    pub async fn deliver_backwards(&self) -> Result<Vec<Delivered>> {
        self.deliver_in_order(true).await
    }

    async fn deliver_in_order(&self, backwards: bool) -> Result<Vec<Delivered>> {
        let sent = self.sends(backwards, None).await?;
        self.quiet().await?;
        Ok(sent)
    }

    async fn sends(&self, backwards: bool, only: Option<&str>) -> Result<Vec<Delivered>> {
        self.send_as(if backwards { Order::NewestFirst } else { Order::OldestFirst }, only).await
    }

    /// To each address of Harbor what the provider has for it, in one order.
    fn letters_as(&self, order: Order, only: Option<&str>) -> Vec<Deliver> {
        let to = |account: &str, of: Option<String>, not_of: Vec<String>| Deliver {
            times: self.notice_times,
            backwards: order == Order::NewestFirst,
            together: order == Order::Together,
            url: format!("{}/v1/payments/notices/{account}", self.doors[0]),
            key: NOTICE_KEY.into(),
            stripe: self.is_at_stripe(),
            only: only.map(Into::into),
            of,
            not_of,
        };
        let mut all = vec![to(&self.provider_account, None, self.own_address.iter().map(|(name, _)| name.clone()).collect())];
        all.extend(self.own_address.iter().map(|(name, account)| to(account, Some(name.clone()), Vec::new())));
        all
    }

    pub(crate) fn letters(&self) -> Vec<Deliver> {
        self.letters_as(Order::OldestFirst, None)
    }

    async fn send_as(&self, order: Order, only: Option<&str>) -> Result<Vec<Delivered>> {
        self.provider_side().delivers(&self.letters_as(order, only)).await
    }

    /// While the provider keeps an answer back, one function of Harbor waits for it, and nobody here waits for that one.
    pub(crate) fn keeps_waiting(&self, so: Option<bool>) {
        if let Some(so) = so {
            self.answers_wait.store(so, Ordering::Relaxed);
        }
    }

    pub(crate) fn is_at_stripe(&self) -> bool {
        self.proxy.is_some()
    }

    /// Two notices about one payment arrive in the same moment. Harbor has done everything for the first but save it when
    /// it takes in the second, so neither can see what the other did.
    ///
    /// With `dies` the power goes right after the first is written down, and Harbor starts again. Nobody sends that
    /// notice again.
    pub async fn notices_cross(&mut self, first: &str, second: &str, dies: bool) -> Result<()> {
        self.they_cross(first, second, dies).await?;
        if dies {
            self.power_cut().await?;
            let (kept,): (i64,) = sqlx::query_as("SELECT count(*) FROM billing.provider_notice WHERE kind = $1").bind(first).fetch_one(&self.pool).await?;
            ensure!(kept == 1, "the power went before {first} was written down, so this story shows nothing");
        } else {
            self.quiet().await?;
        }
        sqlx::raw_sql("DROP TRIGGER proof_waits ON billing.provider_notice; DROP FUNCTION public.proof_waits()").execute(&self.pool).await?;
        if dies {
            self.start().await?;
        }
        Ok(())
    }

    async fn they_cross(&self, first: &str, second: &str, dies: bool) -> Result<()> {
        let mut holds = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(77)").execute(&mut *holds).await?;
        sqlx::raw_sql(
            "CREATE FUNCTION public.proof_waits() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(77); RETURN NEW; END $$",
        )
        .execute(&self.pool)
        .await?;
        let waits_there = format!(
            "CREATE TRIGGER proof_waits BEFORE UPDATE ON billing.provider_notice FOR EACH ROW WHEN (NEW.kind = '{first}') EXECUTE FUNCTION public.proof_waits()"
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(waits_there)).execute(&self.pool).await?;
        let both = async {
            // Harbor has locks of this kind too, so the one above is told by its number.
            let waits =
                "SELECT EXISTS (SELECT 1 FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid WHERE a.datname = current_database() AND NOT l.granted
               AND ((l.locktype = 'advisory' AND l.classid = 0 AND l.objid = 77 AND l.objsubid = 1) IS TRUE) = $1)";
            let mut here = false;
            for _ in 0..100 {
                (here,) = sqlx::query_as(waits).bind(true).fetch_one(&self.pool).await?;
                if here {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            ensure!(here, "the first notice was never taken in, so this story shows nothing");
            let sent = self.sends(false, Some(second));
            let let_go = async {
                // The second is through, or Harbor makes it wait for the first.
                for _ in 0..100 {
                    let (through,): (bool,) =
                        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM billing.provider_notice WHERE kind = $1)").bind(second).fetch_one(&self.pool).await?;
                    let (held,): (bool,) = sqlx::query_as(waits).bind(false).fetch_one(&self.pool).await?;
                    if through || held {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                if dies {
                    // Nothing else is saved any more by then.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    self.relay.cut(Some(Cut::AfterCommit));
                }
                holds.commit().await?;
                anyhow::Ok(())
            };
            let (sent, let_go) = tokio::join!(sent, let_go);
            let_go?;
            sent
        };
        let once = |name: &str, sent: Vec<Delivered>| {
            ensure!(matches!(&sent[..], [d] if (200..300).contains(&d.status)), "{name} was not taken in once: {sent:?}");
            Ok(())
        };
        if dies {
            // Whoever sends the first hears nothing any more.
            let hears = async {
                let _ = self.sends(false, Some(first)).await;
                std::future::pending::<()>().await;
            };
            let both = async {
                both.await?;
                std::future::pending::<Result<()>>().await
            };
            let off = async {
                ensure!(self.relay.went_off(Duration::from_secs(60)).await, "nothing was saved any more, so this story shows nothing");
                Ok(())
            };
            return tokio::select! { () = hears => Ok(()), wrong = both => wrong, ended = off => ended };
        }
        let (one, two) = tokio::join!(self.sends(false, Some(first)), both);
        once(first, one?)?;
        once(second, two?)
    }

    /// The provider pays out what has moved, and says that its report is ready.
    pub async fn payout(&self) -> Result<()> {
        self.bank(Event::Payout).await?;
        self.deliver().await.map(drop)
    }

    /// The money the provider last took from a member.
    pub async fn last_taken(&self, n: usize) -> Result<String> {
        let book = self.book().await?;
        let c = book.charges.iter().rev().find(|c| c.shopper == self.shopper(n) && matches!(c.state, State::Taken | State::Pending));
        Ok(c.with_context(|| format!("nothing was taken from {}", self.told[n].name))?.psp.clone())
    }

    /// The provider's number of the last charge of a member, whatever became of it.
    pub async fn last_asked_for(&self, n: usize) -> Result<String> {
        let id = self.shopper(n);
        let last = self.book().await?.charges.into_iter().rfind(|c| c.shopper == id).context("the provider was never asked")?;
        Ok(last.psp)
    }

    /// The refund the provider gave last.
    pub async fn last_refund(&self) -> Result<String> {
        Ok(self.book().await?.refunds.iter().rev().find(|r| r.state == Back::Given).context("nothing was given back")?.psp.clone())
    }

    /// From now on nobody may ask for this member's method.
    pub fn bar(&mut self, n: usize, why: &str) -> Result<()> {
        self.bar_token(n, token(n), why)
    }

    pub(crate) fn bar_token(&mut self, n: usize, token: String, why: &str) -> Result<()> {
        self.bars.push(Bar { shopper: self.shopper(n), token: Some(token), from: self.clock.now()?, until: None, asked_by: None, why: why.into() });
        Ok(())
    }

    // ------------------------------------------------------------- time

    /// The day at the club. It is far from midnight in every story here.
    pub fn today(&self) -> Result<NaiveDate> {
        Ok(self.clock.now()?.date_naive())
    }

    /// Lets days pass, with the nightly work and the provider's notices in each of them.
    pub async fn days(&mut self, days: u32) -> Result<()> {
        for _ in 0..days {
            self.nights_without_word(1).await?;
            self.deliver().await?;
        }
        Ok(())
    }

    /// Lets days pass in which no notice arrives.
    pub async fn nights_without_word(&mut self, nights: u32) -> Result<()> {
        for _ in 0..nights {
            self.clock.set(self.clock.shift()? + 86_400)?;
            self.database_follows().await?;
            self.nightly().await?;
        }
        Ok(())
    }

    /// An hour goes by, and the hourly work is done.
    pub async fn an_hour_goes_by(&self) -> Result<()> {
        self.minutes(61)?;
        self.database_follows().await?;
        self.nightly().await
    }

    /// An hour goes by, and the hourly work of a server begins. The story goes on beside it, and ends it with the power.
    pub async fn the_hourly_work_begins(&self) -> Result<Child> {
        self.minutes(61)?;
        self.database_follows().await?;
        let mut work = self.harbor()?;
        work.arg("tidy").stdout(Stdio::null()).stderr(Stdio::null());
        work.spawn().context("the hourly work did not start")
    }

    // ------------------------------------------------------------- the billing run

    pub async fn run_in(&self, run: &str, states: &[&str]) -> Result<Value> {
        for _ in 0..600 {
            let now = self.get(&format!("/v1/billing/runs/{run}")).await?;
            if states.contains(&string(&now, "/state").as_str()) {
                return Ok(now);
            }
            ensure!(now["state"] != "failed", "the run failed: {}", now["failure"]);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(anyhow!("the run did not come to {states:?} in a minute"))
    }

    pub async fn act(&self, run: &str, body: Value) -> Result<()> {
        self.act_as(0, run, body).await
    }

    /// The same by either of the two at the desk.
    pub async fn act_as(&self, who: usize, run: &str, body: Value) -> Result<()> {
        let path = format!("/v1/billing/runs/{run}");
        let version = number(&self.get(&path).await?, "/version");
        self.post_version(FINANCE + who, "POST", &path, version, body).await?.done().map(drop)
    }

    /// Works this month out and writes down what the preview shows.
    pub async fn preview(&mut self) -> Result<String> {
        self.work_out(self.today()?, false).await
    }

    /// The same, and somebody has to approve it before it starts.
    pub async fn preview_to_approve(&mut self) -> Result<String> {
        self.work_out(self.today()?, true).await
    }

    async fn work_out(&mut self, month: NaiveDate, approve: bool) -> Result<String> {
        let mut what = json!({ "club_id": self.club, "month": month });
        if approve {
            what["needs_approval"] = true.into();
        }
        let run = self.post("/v1/billing/runs", what).await?.done()?;
        let run = string(&run, "/id");
        self.run_in(&run, &["ready"]).await?;
        let page = self.get(&format!("/v1/billing/runs/{run}/items?limit=200")).await?;
        for item in list(&page["items"]) {
            self.previews.insert((run.clone(), string(item, "/id")), item.clone());
        }
        Ok(run)
    }

    /// Waits until a run billed one member of a shared bill and still hears out the other.
    pub async fn between(&self, run: &str, waits: usize) -> Result<()> {
        if self.rented.is_some() {
            // There the charges wait in a queue, and the run does not wait for any of them.
            tokio::time::sleep(Duration::from_secs(1)).await;
            return Ok(());
        }
        for _ in 0..600 {
            let (now,): (bool,) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = $1::uuid AND account_id = $2::uuid AND state = 'invoiced')
                    AND EXISTS (SELECT 1 FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE i.run_id = $1::uuid AND p.state = 'sent')",
            )
            .bind(run)
            .bind(self.account(waits))
            .fetch_one(&self.pool)
            .await?;
            if now {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        bail!("the run never waited between its two payers")
    }

    /// The two members of a shared bill in the order a run asks for them.
    pub fn order_in_a_run(&self) -> (usize, usize) {
        if self.account(0) < self.account(1) { (0, 1) } else { (1, 0) }
    }

    pub async fn finished(&mut self, run: &str) -> Result<()> {
        self.finished_without_word(run).await?;
        self.deliver().await.map(drop)
    }

    /// Waits until a run has asked for all it can and heard what there is to hear. No notice comes.
    pub async fn finished_without_word(&mut self, run: &str) -> Result<()> {
        if self.asked_everybody(run, true).await? { self.month_is_billed() } else { Ok(()) }
    }

    /// Whether it could ask everybody. A run stands still when the provider refuses the club, and only where somebody looks after
    /// that is it no failure.
    async fn asked_everybody(&self, run: &str, and_heard: bool) -> Result<bool> {
        let mut waited = 0;
        loop {
            let (left,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM billing.run_item i LEFT JOIN billing.payment p ON p.run_item_id = i.id WHERE i.run_id = $1::uuid AND (i.state IN ('new', 'invoiced') OR $2 AND p.state = 'sent')",
            )
            .bind(run)
            .bind(and_heard)
            .fetch_one(&self.pool)
            .await?;
            let state = self.get(&format!("/v1/billing/runs/{run}")).await?;
            if left == 0 && matches!(string(&state, "/state").as_str(), "running" | "done") {
                return Ok(true);
            }
            if self.looked_after && state["state"] == "paused" && state["refused"] == true {
                return Ok(false);
            }
            waited += 1;
            // The regular work looks once a minute for a run that nobody is at.
            ensure!(waited < 1500 && state["state"] != "failed", "the run did not finish: {state}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Whether Harbor charges nobody because the provider refused the club.
    pub(crate) async fn is_refused(&self) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.provider_refusal WHERE ended_at IS NULL)").fetch_one(&self.pool).await?)
    }

    /// A signed in person says that the provider accepts the club again, and every run that waited for it goes on. Where the
    /// provider accepts it, each of them has to come to its end. They may be too early, and then it is refused once more.
    /// Gives whether nothing waits any more.
    pub(crate) async fn somebody_says_it_works(&mut self) -> Result<bool> {
        if !self.is_refused().await? {
            return Ok(true);
        }
        let path = format!("/v1/clubs/{}/billing/works-again", self.club);
        let waits = self.get(&path).await?;
        let runs: Vec<(String, NaiveDate)> =
            list(&waits["runs"]).iter().map(|r| Ok((string(r, "/run_id"), string(r, "/month").parse()?))).collect::<Result<_>>()?;
        let (paused,): (i64,) = sqlx::query_as("SELECT count(*) FROM billing.run WHERE state = 'paused'").fetch_one(&self.pool).await?;
        ensure!(paused == runs.len() as i64, "{paused} runs stand still because the provider refused the club, and a person is shown {waits}");
        let ids: Vec<&String> = runs.iter().map(|r| &r.0).collect();
        self.at_the_desk(&path, json!({ "runs": ids })).await?.done()?;
        for (run, month) in runs {
            if self.asked_everybody(&run, true).await? {
                let last = month + chrono::Months::new(1) - Days::new(1);
                self.billed = Some(self.billed.map_or(last, |b| b.max(last)));
            }
        }
        let still = self.is_refused().await?;
        let refuses: bool = self.http.get(format!("{}/bank/refuses", self.provider.url)).send().await?.json().await?;
        ensure!(!still || refuses, "NOBODY IS CHARGED: the provider accepts the club, a person said so, and Harbor still waits");
        Ok(!still)
    }

    /// Waits until a run has made a payment of every bill, whether or not anybody answered.
    pub async fn asked_all(&mut self, run: &str) -> Result<()> {
        for _ in 0..600 {
            let (left,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM billing.run_item i WHERE i.run_id = $1::uuid AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.run_item_id = i.id)",
            )
            .bind(run)
            .fetch_one(&self.pool)
            .await?;
            if left == 0 {
                return self.month_is_billed();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("one slow answer keeps a run from asking for the others: {}", self.get(&format!("/v1/billing/runs/{run}")).await?)
    }

    pub(crate) fn month_is_billed(&mut self) -> Result<()> {
        let first = self.today()?.format("%Y-%m-01").to_string().parse::<NaiveDate>()?;
        self.billed = Some(first + chrono::Months::new(1) - Days::new(1));
        Ok(())
    }

    /// Bills this month from the preview to the end.
    pub async fn bill(&mut self) -> Result<String> {
        self.bill_month(self.today()?).await
    }

    /// The same for the month of another day. The months before this one are to be billed as well by then.
    pub async fn bill_month(&mut self, day: NaiveDate) -> Result<String> {
        let run = self.work_out(day, false).await?;
        self.act(&run, json!({ "action": "start" })).await?;
        self.finished(&run).await?;
        Ok(run)
    }

    // ------------------------------------------------------------- the three books

    /// Every list a payer is on, and what the days are worth that a list calls not billed.
    async fn listed(&self, n: usize, owes: i64) -> Result<(Vec<String>, i64)> {
        let account = self.account(n);
        let (mut why, mut not_billed) = (Vec::new(), 0);
        let debts = self.get(&format!("/v1/billing/debts?club_id={}&limit=200", self.club)).await?;
        if list(&debts["debts"]).iter().any(|d| d["account_id"] == account) {
            why.push("debts".to_string());
        }
        for p in self.payments(n).await? {
            if matches!(string(&p, "/state").as_str(), "sent" | "unknown" | "pending") {
                why.push("a payment without an answer".into());
            }
        }
        // The release from before has no list of what waits for a decision.
        if !self.older && self.to_decide(n).await?.iter().any(|f| f["kind"] == "refused") {
            why.push("a charge that the provider did not try".into());
        }
        if !self.older && !self.undecided_bills(n).await?.is_empty() {
            why.push("the bills of places that have ended".into());
        }
        let runs = self.get(&format!("/v1/billing/runs?club_id={}&kind=bill", self.club)).await?;
        // Days that Harbor leaves to another system count only with the amount the list gives. Two runs of a month list the same days.
        let mut waits: HashMap<String, i64> = HashMap::new();
        for run in list(&runs).iter().filter(|r| r["state"] == "done") {
            let mut in_this = 0;
            let check = self.get(&format!("/v1/billing/runs/{}/check", string(run, "/id"))).await?;
            for l in list(&check["listed"]).iter().filter(|l| l["account_id"] == account) {
                why.push(format!("the check of a run: {}", string(l, "/reason")));
                if l["reason"] == "not_billed" {
                    let day = |path: &str| string(run, path).parse::<NaiveDate>().with_context(|| format!("the run has no {path}"));
                    let whole = (day("/period_end")? - day("/period_start")?).num_days() + 1;
                    not_billed += plain::part(self.told[n].monthly, number(l, "/days"), whole).max(number(l, "/amount_minor"));
                } else if l["reason"] == "other_system" {
                    in_this += number(l, "/amount_minor");
                }
            }
            let most = waits.entry(string(run, "/period_start")).or_default();
            *most = in_this.max(*most);
        }
        not_billed += waits.values().sum::<i64>();
        // The page with every month that nobody was billed for, also when later bills have passed over it and no run is about it any
        // more. The check of a run can be about the same days, so they count once. A program that has no such page lists nothing there.
        let page = self.send(0, "GET", &format!("/v1/billing/unbilled?club_id={}", self.club), &[], None).await?;
        if page.status != 404 {
            let mine: Vec<i64> = list(&page.done()?["months"]).iter().filter(|l| l["account_id"] == account).map(|l| number(l, "/amount_minor")).collect();
            if !mine.is_empty() {
                why.push("the months nobody was billed for".into());
                not_billed = not_billed.max(mine.iter().sum());
            }
        }
        // A bill that is a few days old, or is sent with terms, is nobody's work yet.
        let (due,): (Option<NaiveDate>,) = sqlx::query_as("SELECT min(due_on) FROM billing.invoice_standing WHERE account_id = $1::uuid AND open_minor > 0")
            .bind(account)
            .fetch_one(&self.pool)
            .await?;
        if owes > 0 && due.is_some_and(|d| (self.today().unwrap_or(d) - d).num_days() <= GRACE) {
            why.push(NOT_LATE.into());
        }
        Ok((why, not_billed))
    }

    pub async fn books(&self) -> Result<Books> {
        let mut b =
            Books { provider: self.book().await?, harbor_key: KEY.into(), bars: self.bars.clone(), two_runs: self.two_runs.clone(), ..Books::default() };
        let first: NaiveDate = "2031-03-01".parse()?;
        for n in (0..self.told.len()).filter(|n| self.told[*n].gone_into.is_none()) {
            let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
            let owes = number(&account, "/owes_minor");
            let (listed, not_billed) = self.listed(n, owes).await?;
            let mut p = Payer {
                name: self.told[n].name.clone(),
                harbor_owes: owes,
                harbor_credit: number(&account, "/credit_minor"),
                listed,
                not_billed,
                ..Payer::default()
            };
            if self.old.is_some() {
                self.open_elsewhere(n, &mut p).await?;
            }
            for (_, t) in self.told.iter().enumerate().filter(|(m, t)| *m == n || t.gone_into == Some(n)) {
                p.shoppers.push(t.shopper.clone());
                p.owed += self.billed.map_or(0, |through| plain::months(t.monthly, first, through)) + t.owed_besides;
                p.gifts_bought += t.gifts_bought;
                p.forgiven += t.forgiven;
                p.goodwill += t.goodwill;
                p.hand_in += t.hand_in;
                p.gifts_used += t.gifts_used;
                p.gifts_as_credit += t.gifts_as_credit;
                p.gifts_spent += t.gifts_spent;
                p.taken_wrongly += t.taken_wrongly + t.paid_late;
                p.paid_late += t.paid_late;
            }
            self.moments(n, &mut p).await?;
            if self.rested {
                b.unpaid.extend(self.unpaid(n, &p).await?);
            }
            b.payers.push(p);
        }
        b.bills = self.bills().await?;
        let matching = self.get(&format!("/v1/billing/matching?club_id={}", self.club)).await?;
        for payout in list(&matching["payouts"]) {
            for l in list(&self.get(&format!("/v1/billing/payouts/{}", string(payout, "/id"))).await?) {
                b.paid_out.push(PaidOut {
                    provider_ref: string(l, "/provider_ref"),
                    amount: number(l, "/gross_minor"),
                    fee: number(l, "/fee_minor"),
                    problem: l["problem"].as_str().map(Into::into),
                });
            }
        }
        for n in 0..self.told.len() {
            for p in self.payments(n).await?.iter().filter(|p| matches!(string(p, "/how").as_str(), "card" | "bank") && p["cause"] != "history") {
                let id = string(p, "/id");
                let (credit, for_bill, asked): (i64, Option<String>, DateTime<Utc>) = sqlx::query_as(
                    "SELECT coalesce((SELECT -sum(e.amount_minor) FROM billing.ledger_entry e WHERE e.account_id = p.account_id AND e.ledger_code = 'credit' AND e.created_at < p.created_at), 0)::bigint,
                       p.invoice_id::text, p.created_at FROM billing.payment p WHERE p.id = $1::uuid",
                )
                .bind(&id)
                .fetch_one(&self.pool)
                .await?;
                let (waited, since) = self.undecided.get(&id).map_or((0, None), |(amount, at)| (*amount, Some(*at)));
                let kept = self.kept.lock().map_err(|_| anyhow!("nobody knows what was kept"))?.clone();
                b.payments.push(Paid {
                    id: id.clone(),
                    state: string(p, "/state"),
                    taken: p["taken_minor"].as_i64(),
                    currency: string(p, "/currency"),
                    psp: p["provider_ref"].as_str().map(Into::into),
                    look: !p["look"].is_null(),
                    note: string(p, "/look"),
                    credit_before: credit,
                    beside_undecided: waited,
                    decided: since.and_then(|since| kept.iter().map(|k| k.at).filter(|at| *at >= since).min()),
                    by_itself: !matches!(string(p, "/cause").as_str(), "staff" | "member" | "desk" | "history" | "link"),
                    for_bill,
                    asked,
                });
                // The provider does not know who paid on a page.
                for c in b.provider.charges.iter_mut().filter(|c| c.token == PAGE && c.reference == id) {
                    c.shopper = self.told[n].shopper.clone();
                }
                let name = &self.told[self.told[n].gone_into.unwrap_or(n)].name;
                if let (Some(why), Some(payer)) = (p["look"].as_str(), b.payers.iter_mut().find(|p| p.paid_late > 0 && p.name == *name)) {
                    payer.double_on.push(why.to_string());
                }
                let whole = self.get(&format!("/v1/payments/{id}")).await?;
                let open: i64 = list(&whole["disputes"]).iter().filter(|d| d["state"] == "open").map(|d| number(d, "/amount_minor")).sum();
                if open > 0 && !p["look"].is_null() {
                    let name = &self.told[self.told[n].gone_into.unwrap_or(n)].name;
                    if let Some(payer) = b.payers.iter_mut().find(|p| p.name == *name) {
                        payer.disputed += open;
                        payer.listed.push("a payment in dispute".into());
                    }
                }
                for r in list(&whole["refunds"]) {
                    b.refunds.push(GivenBack { id: string(r, "/id"), state: string(r, "/state"), amount: number(r, "/amount_minor") });
                }
                let item: Option<(String, String)> = sqlx::query_as(
                    "SELECT i.run_id::text, i.id::text FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE p.id = $1::uuid",
                )
                .bind(&id)
                .fetch_optional(&self.pool)
                .await?;
                if let Some((run, shown)) = item.and_then(|key| Some((key.0.clone(), self.previews.get(&key)?))) {
                    // The label is what a person sees, and ends with the number of the member.
                    let token = shown["method"].as_str().and_then(behind);
                    // A preview promises what it says is charged. Only credit that came later makes it less.
                    let amount = shown["charged_minor"].as_i64().unwrap_or_else(|| number(shown, "/total_minor"));
                    let whose = (run, self.account(n).to_owned());
                    let credit = self.credit_since.get(&whose).copied().unwrap_or_default();
                    let left_out = self.named_left_out.get(&whose).copied().unwrap_or_default();
                    b.shown.push(Shown { payment: id, amount, currency: string(shown, "/currency"), token, credit, left_out });
                }
            }
        }
        Ok(b)
    }

    /// When a payer was billed and when they handed money in, also on a record that went into theirs.
    async fn moments(&self, n: usize, p: &mut Payer) -> Result<()> {
        let accounts: Vec<String> = self
            .told
            .iter()
            .enumerate()
            .filter(|(m, t)| (*m == n || t.gone_into == Some(n)) && !t.account.is_empty())
            .map(|(_, t)| t.account.clone())
            .collect();
        p.bills = sqlx::query_as(
            "SELECT created_at, amount_minor FROM billing.ledger_line WHERE account_id = ANY($1::uuid[]) AND ledger_code = 'receivable' AND kind IN ('invoice', 'opening')",
        )
        .bind(&accounts)
        .fetch_all(&self.pool)
        .await?;
        p.by_hand = sqlx::query_as(
            "SELECT created_at, taken_minor FROM billing.payment WHERE account_id = ANY($1::uuid[]) AND how NOT IN ('card', 'bank') AND state = 'paid' AND cause <> 'history'
             UNION ALL SELECT r.created_at, -r.amount_minor FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id
               WHERE p.account_id = ANY($1::uuid[]) AND p.how NOT IN ('card', 'bank') AND r.state = 'done'",
        )
        .bind(&accounts)
        .fetch_all(&self.pool)
        .await?;
        let kept = self.kept.lock().map_err(|_| anyhow!("nobody knows what was kept"))?;
        p.kept = kept.iter().filter(|k| accounts.contains(&k.account)).map(|k| (k.at, k.amount)).collect();
        Ok(())
    }

    /// Every bill with what was put against it, credit notes included.
    async fn bills(&self) -> Result<Vec<Bill>> {
        let bills: Vec<(String, i64)> =
            sqlx::query_as("SELECT id::text, total_minor FROM billing.invoice WHERE kind = 'invoice' ORDER BY id").fetch_all(&self.pool).await?;
        let all: Vec<(String, DateTime<Utc>, Option<String>, i64)> = sqlx::query_as(
            "SELECT invoice_id::text, created_at, CASE WHEN kind = 'payment' THEN source_id::text END, amount_minor FROM billing.settlement
             UNION ALL SELECT credits_id::text, created_at, NULL, total_minor FROM billing.invoice WHERE credits_id IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut put: HashMap<String, Vec<Put>> = HashMap::new();
        for (bill, at, payment, amount) in all {
            put.entry(bill).or_default().push(Put { at, payment, amount });
        }
        Ok(bills.into_iter().map(|(id, total)| Bill { put: put.remove(&id).unwrap_or_default(), id, total }).collect())
    }

    /// The bills of a payer that are due and open. Days of grace are only for those who have
    /// nothing that Harbor could charge by itself.
    async fn unpaid(&self, n: usize, p: &Payer) -> Result<Vec<Unpaid>> {
        let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
        let can_wait = account["way_to_pay"] != "chosen" || self.bars.iter().any(|b| p.shoppers.contains(&b.shopper) && b.until.is_none());
        let latest = self.today()? - Days::new(if can_wait { GRACE as u64 } else { 1 });
        let bills: Vec<(String, i64, NaiveDate, bool)> = sqlx::query_as(
            "SELECT i.id::text, i.open_minor, i.due_on, EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = i.account_id AND p.how IN ('card', 'bank')
                AND p.cause <> 'history' AND p.state <> 'missed' AND (p.invoice_id = i.id OR p.invoice_id IS NULL AND p.created_at >= i.created_at))
             FROM billing.invoice_standing i WHERE i.account_id = $1::uuid AND i.open_minor > 0 AND i.due_on <= $2",
        )
        .bind(self.account(n))
        .bind(latest)
        .fetch_all(&self.pool)
        .await?;
        let reasons: Vec<String> = p.listed.iter().filter(|l| *l != NOT_LATE).cloned().collect();
        let unpaid = |(bill, open, due_on, tried)| Unpaid { payer: p.name.clone(), bill, open, due_on, tried, reasons: reasons.clone() };
        Ok(bills.into_iter().map(unpaid).collect())
    }

    /// Lets some days go by in which nobody does anything, and from then on wants every bill that
    /// is due to have been asked for.
    pub async fn rest(&mut self) -> Result<()> {
        self.days(3).await?;
        self.rested = true;
        Ok(())
    }

    /// The books are held against each other in the middle of a story.
    pub async fn holds(&self) -> Result<()> {
        self.none_is_broken(&self.books().await?.broken()).await
    }

    /// Fails when a rule is broken, with everything the payers it is about were billed and paid.
    async fn none_is_broken(&self, broken: &[Broken]) -> Result<()> {
        if broken.is_empty() {
            return Ok(());
        }
        let said: String = broken.iter().map(|b| format!("\nrule {}: {}", b.rule, b.what)).collect();
        let (named, others): (Vec<_>, Vec<_>) = self.whose().into_iter().partition(|w| said.contains(&w.name) || said.contains(&w.shopper));
        let about = if named.is_empty() { others } else { named };
        self.told_all.store(true, Ordering::Relaxed);
        let history = history::told(&self.database, &self.provider.url, &about).await.unwrap_or_else(|e| format!("What was paid cannot be told: {e:#}"));
        bail!("{said}\n{history}")
    }

    fn whose(&self) -> Vec<Whose> {
        let known = self.told.iter().filter(|t| !t.account.is_empty());
        known.map(|t| Whose { name: t.name.clone(), shopper: t.shopper.clone(), account: t.account.clone() }).collect()
    }

    /// What waits for a decision about a member's payments, as the page Owed shows it.
    pub async fn to_decide(&self, n: usize) -> Result<Vec<Value>> {
        let all = self.get(&format!("/v1/billing/failures?club_id={}&held=true", self.club)).await?;
        Ok(list(&all).iter().filter(|f| f["account_id"] == self.account(n)).cloned().collect())
    }

    /// Somebody says that the provider will not collect a payment any more. Gives whether Harbor took their word.
    pub async fn was_not_collected(&self, payment: &str) -> Result<bool> {
        let body = json!({ "action": "not_collected", "reason": "The provider was asked" });
        self.post_as(FINANCE, &format!("/v1/billing/failures/{payment}"), body).await?.went()
    }

    /// The end of every story: the books are held against each other, then the power goes, Harbor
    /// starts again, a night passes, and they are held against each other once more.
    pub async fn proven(mut self) -> Result<()> {
        let books = self.books().await?;
        let mut broken = books.broken();
        let charges = |b: &Book| b.charges.iter().map(|c| (c.psp.clone(), c.amount, c.state)).collect::<Vec<_>>();
        let before = (charges(&books.provider), books.provider.refunds.len());
        self.power_cut().await?;
        self.start().await?;
        self.nightly().await?;
        self.deliver().await?;
        let after = self.books().await?;
        if before != (charges(&after.provider), after.provider.refunds.len()) {
            broken.push(Broken { rule: 7, what: format!("starting again moved money: {before:?} became {:?}", charges(&after.provider)) });
        }
        broken.extend(after.broken().into_iter().filter(|b| !broken.contains(b)).collect::<Vec<_>>());
        if let Some(cloud) = self.cloud() {
            let (holding, off_by) = cloud.trouble();
            ensure!(off_by < 60, "a function's clock was {off_by} seconds away from the story's, so nothing here can be believed");
            let refused = cloud.refused();
            ensure!(refused.is_empty(), "AWS REFUSES WHAT HARBOR DOES: {}", refused.join("; "));
            // In a real install an alarm goes off, and the work is kept. It counts when no list shows what is missing.
            for why in &holding {
                eprintln!("a queue gave up on {why}");
            }
        }
        self.none_is_broken(&broken).await?;
        let came_back = after.came_back();
        if !came_back.is_empty() {
            eprintln!("{}\n{}", came_back.join("\n"), history::told(&self.database, &self.provider.url, &self.whose()).await?);
        }
        self.told_all.store(true, Ordering::Relaxed);
        Ok(())
    }
}

/// A story that stopped before its books were held against each other says what was paid until then.
impl Drop for World {
    fn drop(&mut self) {
        if self.told_all.load(Ordering::Relaxed) {
            return;
        }
        let (database, provider, whose) = (self.database.clone(), self.provider.url.clone(), self.whose());
        // This can be the only thread of the story, and it cannot wait for anything while it ends.
        let told = std::thread::spawn(move || {
            let here = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
            here.block_on(async { tokio::time::timeout(Duration::from_secs(20), history::told(&database, &provider, &whose)).await.ok()?.ok() })
        });
        if let Ok(Some(told)) = told.join() {
            eprintln!("{told}");
        }
    }
}
