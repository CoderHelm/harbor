//! What happens at a scan, and what goes on behind it.

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::Utc;
use harbor_core::access::{AllowList, Device, EntryDecision, MachineAnswer, MachineEntry, MachineReport, decide_offline, is_code, open_list};
use harbor_core::phone_code::{Seen, is_phone_code};
use uuid::Uuid;

use crate::drivers::{Door, Scanner};
use crate::link::{AT_THE_DOOR, Link, Trouble};
use crate::store::{Identity, Store};

const BATCH: usize = 200;
const LIST_EVERY: Duration = Duration::from_secs(300);
const REPORT_EVERY: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_secs(10);

pub struct Desk {
    identity: Identity,
    public_key: Vec<u8>,
    link: Link,
    store: Mutex<Store>,
    list: Mutex<Option<AllowList>>,
    /// Codes that opened this door while it had no link.
    seen: Mutex<Seen>,
    door: Option<Mutex<Box<dyn Door>>>,
    devices: Mutex<Vec<Device>>,
    /// Wakes the sender when something was written down.
    news: (Mutex<bool>, Condvar),
}

/// A thread that broke while it held a lock must not close the door for everybody after.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How a scan ended.
#[derive(Debug)]
pub struct Shown {
    pub decision: EntryDecision,
    pub offline: bool,
}

impl Desk {
    pub fn open(folder: &Path, identity: Identity, door: Option<Box<dyn Door>>) -> anyhow::Result<Arc<Self>> {
        let store = Store::open(folder, &identity)?;
        let public_key = hex::decode(&identity.paired.public_key)?;
        // The list from before a restart is checked again: a changed file opens no door.
        let list =
            store.list()?.and_then(|l| open_list(&public_key, identity.paired.club_id, &l).map_err(|why| eprintln!("The kept list is not used: {why}.")).ok());
        let link = Link::new(&identity.server, &identity.paired.key);
        let devices = door.iter().map(|d| Device { name: d.name(), kind: "door".into(), working: true, detail: None }).collect();
        Ok(Arc::new(Self {
            identity,
            public_key,
            link,
            store: Mutex::new(store),
            list: Mutex::new(list),
            seen: Mutex::default(),
            door: door.map(Mutex::new),
            devices: Mutex::new(devices),
            news: Default::default(),
        }))
    }

    pub fn waiting(&self) -> usize {
        lock(&self.store).waiting()
    }

    /// Harbor takes longer where it asks another system first, and says in the list how long. Giving up before that would let the
    /// list decide while a no is on its way.
    fn patience(&self) -> Duration {
        lock(&self.list).as_ref().and_then(|l| l.wait_ms).map_or(AT_THE_DOOR, |ms| AT_THE_DOOR.max(Duration::from_millis(ms.into())))
    }

    /// Decides, writes it down, and only then opens.
    pub fn scan(&self, text: &str) -> anyhow::Result<Shown> {
        let (answer, offline) = match self.link.check(text, self.patience()) {
            Ok(answer) => (answer, false),
            Err(Trouble::Down(_)) => (self.alone(text), true),
            Err(Trouble::SwitchedOff) => {
                self.stop_opening()?;
                anyhow::bail!(Trouble::SwitchedOff);
            }
            Err(Trouble::Refused(why)) => (MachineAnswer { person_id: None, decision: EntryDecision::no("unknown", why) }, false),
        };
        let d = answer.decision;
        lock(&self.store).write_down(|sequence| MachineEntry {
            id: Uuid::now_v7(),
            sequence,
            person_id: answer.person_id,
            let_in: d.allowed,
            how: if is_code(text) || is_phone_code(text) { "code" } else { "card" }.into(),
            reason: d.reason.clone(),
            words: d.words.clone(),
            offline,
            happened_at: Utc::now(),
        })?;
        if let Some(door) = self.door.as_ref().filter(|_| d.allowed) {
            let mut door = lock(door);
            let opened = door.open();
            self.note(&door.name(), "door", opened.as_ref().err());
        }
        *lock(&self.news.0) = true;
        self.news.1.notify_all();
        Ok(Shown { decision: d, offline })
    }

    fn alone(&self, text: &str) -> MachineAnswer {
        match &*lock(&self.list) {
            Some(list) => {
                let (person_id, decision) = decide_offline(list, &self.public_key, &mut lock(&self.seen), text, Utc::now());
                MachineAnswer { person_id, decision }
            }
            None => MachineAnswer { person_id: None, decision: EntryDecision::no("not_on_list", "The door has no list yet. Ask at the desk.") },
        }
    }

    /// A machine that was switched off opens for nobody, with a link or without.
    fn stop_opening(&self) -> anyhow::Result<()> {
        *lock(&self.list) = None;
        lock(&self.store).forget_list()
    }

    fn note(&self, name: &str, kind: &str, problem: Option<&anyhow::Error>) {
        let now = Device { name: name.into(), kind: kind.into(), working: problem.is_none(), detail: problem.map(|p| format!("{p:#}")) };
        let mut all = lock(&self.devices);
        match all.iter_mut().find(|d| d.name == now.name) {
            Some(d) => *d = now,
            None => all.push(now),
        }
    }

    /// Sends what is written down, oldest first, until Harbor has all of it.
    pub fn send(&self) -> Result<(), Trouble> {
        loop {
            let batch = lock(&self.store).unsent(BATCH);
            if batch.is_empty() {
                return Ok(());
            }
            let taken = self.link.send(&batch)?;
            lock(&self.store).taken(taken.sequence).map_err(|e| Trouble::Down(format!("{e:#}")))?;
        }
    }

    pub fn fetch_list(&self) -> Result<(), Trouble> {
        let signed = self.link.list()?;
        let list = open_list(&self.public_key, self.identity.paired.club_id, &signed).map_err(|why| Trouble::Refused(why.into()))?;
        lock(&self.store).save_list(&signed).map_err(|e| Trouble::Down(format!("{e:#}")))?;
        *lock(&self.list) = Some(list);
        Ok(())
    }

    pub fn report(&self) -> Result<(), Trouble> {
        let devices = lock(&self.devices).clone();
        self.link.report(&MachineReport {
            program_version: env!("CARGO_PKG_VERSION").into(),
            platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            devices,
        })
    }

    /// Keeps Harbor and this machine up to date with each other. Ends only when the machine is switched off.
    pub fn keep_up(&self) -> anyhow::Result<()> {
        let (mut listed, mut reported): (Option<Instant>, Option<Instant>) = (None, None);
        let due = |last: Option<Instant>, every| last.is_none_or(|t| t.elapsed() >= every);
        let mut up = true;
        loop {
            let mut work = || -> Result<(), Trouble> {
                self.send()?;
                if due(listed, LIST_EVERY) {
                    self.fetch_list()?;
                    listed = Some(Instant::now());
                }
                if due(reported, REPORT_EVERY) {
                    self.report()?;
                    reported = Some(Instant::now());
                }
                Ok(())
            };
            match work() {
                Ok(()) if !up => {
                    up = true;
                    eprintln!("The link is back, and Harbor has everything.");
                }
                Ok(()) => {}
                Err(Trouble::SwitchedOff) => {
                    self.stop_opening()?;
                    anyhow::bail!(Trouble::SwitchedOff);
                }
                Err(e) if up => {
                    up = false;
                    eprintln!("{e}. The door goes on with the list it has.");
                }
                Err(_) => {}
            }
            let news = lock(&self.news.0);
            let mut news = self.news.1.wait_timeout_while(news, LOOK_EVERY, |n| !*n).unwrap_or_else(PoisonError::into_inner).0;
            *news = false;
        }
    }

    /// Reads from a scanner until there is nothing more to read.
    pub fn read_from(&self, mut scanner: Box<dyn Scanner>) -> anyhow::Result<()> {
        let name = scanner.name();
        self.note(&name, "scanner", None);
        loop {
            match scanner.next() {
                Ok(Some(text)) => {
                    self.note(&name, "scanner", None);
                    let shown = self.scan(&text)?;
                    let alone = if shown.offline { " (no link)" } else { "" };
                    println!("{}: {}{alone}", if shown.decision.allowed { "Come in" } else { "Stop" }, shown.decision.words);
                }
                Ok(None) => return Ok(()),
                Err(e) => {
                    self.note(&name, "scanner", Some(&e));
                    eprintln!("{name}: {e:#}. Trying again.");
                    std::thread::sleep(Duration::from_secs(5));
                }
            }
        }
    }
}
