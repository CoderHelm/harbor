//! What every connector has to show before anybody uses it, with answers that are recorded and invented.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Call, Connector, Gathered, Later, Settings, Stop, Wire, settle};
use crate::check::{Folder, Known, Severity, check};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recorded {
    pub settings: Settings,
    /// Old ids of rows that the import has to refuse, because the app does not say enough about them.
    #[serde(default)]
    pub refused: Vec<String>,
    pub answers: Vec<Answered>,
    /// Each stands in for the answer to the same call, and has to stop the read.
    pub wrong: Vec<Wrong>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answered {
    pub path: String,
    #[serde(default)]
    pub query: Settings,
    #[serde(default)]
    pub post: Option<Value>,
    pub answer: Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wrong {
    pub why: String,
    #[serde(flatten)]
    pub instead: Answered,
}

impl Answered {
    fn answers(&self, call: &Call) -> bool {
        self.path == call.path && self.post == call.post && self.query == call.query.iter().cloned().collect::<Settings>()
    }
}

/// An app that only knows its recorded answers.
pub struct Pretend<'a> {
    connector: &'a dyn Connector,
    recorded: &'a Recorded,
    instead: Option<(&'a Answered, Result<Value, Stop>)>,
    pub calls: Vec<Call>,
}

impl<'a> Pretend<'a> {
    pub fn new(connector: &'a dyn Connector, recorded: &'a Recorded) -> Self {
        Self { connector, recorded, instead: None, calls: Vec::new() }
    }
}

impl Wire for Pretend<'_> {
    fn ask(&mut self, call: Call) -> Later<'_, Value> {
        let said = if !self.connector.about().allows(&call) {
            Err(Stop::NotListed(call.path.clone()))
        } else if let Some((_, said)) = self.instead.as_ref().filter(|(of, _)| of.answers(&call)) {
            said.clone()
        } else {
            let found = self.recorded.answers.iter().find(|a| a.answers(&call));
            found.map(|a| a.answer.clone()).ok_or_else(|| Stop::Broke { at: call.path.clone(), why: format!("Nothing is recorded for {call:?}") })
        };
        self.calls.push(call);
        Box::pin(async move { said })
    }
}

/// Recorded answers are there at once, so nothing ever has to wait.
pub fn at_once<T>(work: impl Future<Output = T>) -> T {
    match pin!(work).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(done) => done,
        Poll::Pending => panic!("a connector may wait for nothing but its wire"),
    }
}

fn read(it: &dyn Connector, wire: &mut Pretend<'_>, settings: &Settings, pause: bool) -> Result<Folder, Stop> {
    let mut so_far = Gathered::default();
    while !so_far.done() {
        at_once(so_far.step(it, wire, settings, None))?;
        if pause {
            let kept = serde_json::to_vec(&so_far).map_err(|e| Stop::shape("The read", e.to_string()))?;
            so_far = serde_json::from_slice(&kept).map_err(|e| Stop::shape("The read", e.to_string()))?;
        }
    }
    so_far.folder(it, "pretend", true)
}

/// Everything that is wrong with a connector. It is ready for a first real try when this is empty.
pub fn run(it: &dyn Connector, recorded: &Recorded) -> Vec<String> {
    let about = it.about();
    let mut wrong = Vec::new();
    let settings = match settle(about, &recorded.settings) {
        Ok(settings) => settings,
        Err(stop) => return vec![format!("The recorded settings are refused: {stop}")],
    };
    if let Err(stop) = it.host(&settings) {
        wrong.push(format!("It has no address: {stop}"));
    }
    let mut wire = Pretend::new(it, recorded);
    let whole = match read(it, &mut wire, &settings, false) {
        Ok(folder) => folder,
        Err(stop) => return vec![format!("It cannot read its own recorded answers: {stop}")],
    };
    let calls = wire.calls;
    for name in &about.gives {
        if whole.get(&format!("{name}.csv")).is_none_or(|f| f.iter().filter(|b| **b == b'\n').count() < 2) {
            wrong.push(format!("It says that it brings {name}, and its recorded answers show none."));
        }
    }
    match check(&whole, &Known::new()) {
        Err(e) => wrong.push(format!("The import cannot read what it brings: {e}")),
        Ok(checked) => {
            let refused: BTreeSet<(String, String)> = checked
                .problems
                .iter()
                .filter(|p| p.severity == Severity::Refused)
                .map(|p| {
                    (p.old_id.clone().unwrap_or_default(), format!("The import refuses {} {}: {}", p.file, p.old_id.as_deref().unwrap_or("itself"), p.message))
                })
                .collect();
            for id in recorded.refused.iter().filter(|id| !refused.iter().any(|(old, _)| old == *id)) {
                wrong.push(format!("{id} has to be refused, and it was not."));
            }
            for (_, said) in refused.iter().filter(|(old, _)| !recorded.refused.contains(old)) {
                wrong.push(said.clone());
            }
        }
    }
    match read(it, &mut Pretend::new(it, recorded), &settings, true) {
        Ok(folder) if folder == whole => {}
        Ok(_) => wrong.push("Stopping after each page and going on gives other files than reading at once.".into()),
        Err(stop) => wrong.push(format!("It cannot go on after it was stopped: {stop}")),
    }
    let mut stops = |why: &str, of: &Answered, said: Result<Value, Stop>| {
        let mut wire = Pretend::new(it, recorded);
        wire.instead = Some((of, said));
        if read(it, &mut wire, &settings, false).is_ok() {
            wrong.push(format!("It went on although {why}, at {}.", of.path));
        }
    };
    for of in recorded.answers.iter().filter(|a| calls.iter().any(|c| a.answers(c))) {
        stops("the key was refused", of, Err(Stop::Key));
        stops("the app asked it to slow down", of, Err(Stop::TooMany));
        stops("the answer was not what it knows", of, Ok(json!("<html>")));
        stops("the answer was empty", of, Ok(json!({})));
    }
    for w in &recorded.wrong {
        if !calls.iter().any(|c| w.instead.answers(c)) {
            stops("nothing ever asks for this answer", &w.instead, Ok(w.instead.answer.clone()));
        } else {
            stops(&w.why, &w.instead, Ok(w.instead.answer.clone()));
        }
    }
    wrong
}
