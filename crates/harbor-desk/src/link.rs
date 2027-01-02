//! Talking to Harbor.

use std::time::Duration;

use harbor_core::access::{EntriesTaken, MachineAnswer, MachineCheck, MachineEntry, MachineReport, Paired, SignedList};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Somebody is standing at the door, so a slow answer is no answer. A link that is down is noticed this soon too.
pub const AT_THE_DOOR: Duration = Duration::from_millis(1500);
const OTHERWISE: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub enum Trouble {
    /// No link, or Harbor is not itself. The door decides alone.
    Down(String),
    /// Harbor does not know this machine any more.
    SwitchedOff,
    /// Harbor said no, and why.
    Refused(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Down(why) => write!(f, "no link to Harbor: {why}"),
            Trouble::SwitchedOff => f.write_str("this machine is switched off in Harbor"),
            Trouble::Refused(why) => f.write_str(why),
        }
    }
}
impl std::error::Error for Trouble {}

pub struct Link {
    agent: ureq::Agent,
    server: String,
    key: String,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(AT_THE_DOOR))
        .user_agent(concat!("harbor-desk/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn read<T: DeserializeOwned>(answer: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<T, Trouble> {
    let mut answer = answer.map_err(|e| Trouble::Down(e.to_string()))?;
    let status = answer.status().as_u16();
    // The list of a large club is a few megabytes.
    let text = answer.body_mut().with_config().limit(64 * 1024 * 1024).read_to_string().map_err(|e| Trouble::Down(e.to_string()))?;
    match status {
        // Only Harbor's own words count. The page a hotel puts in front of its network is no answer.
        401 if text.contains("\"switched_off\"") => Err(Trouble::SwitchedOff),
        400..=499 => {
            let told: Option<String> = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v["detail"].as_str().map(Into::into));
            told.map_or_else(|| Err(Trouble::Down(format!("it answered {status}"))), |t| Err(Trouble::Refused(t)))
        }
        200..=299 => serde_json::from_str(if text.is_empty() { "null" } else { &text }).map_err(|_| Trouble::Down("the answer was not Harbor's".into())),
        _ => Err(Trouble::Down(format!("it answered {status}"))),
    }
}

/// Trades the code from the back office for a key.
pub fn pair(server: &str, code: &str) -> Result<Paired, Trouble> {
    read(agent().post(format!("{server}/v1/machine/pair")).header("X-Harbor-Pair", code).config().timeout_global(Some(OTHERWISE)).build().send_empty())
}

impl Link {
    pub fn new(server: &str, key: &str) -> Self {
        Self { agent: agent(), server: server.into(), key: key.into() }
    }
    fn post<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize, within: Duration) -> Result<T, Trouble> {
        read(
            self.agent
                .post(format!("{}{path}", self.server))
                .header("X-Harbor-Machine", &self.key)
                .config()
                .timeout_global(Some(within))
                .build()
                .send_json(body),
        )
    }
    pub fn check(&self, text: &str, within: Duration) -> Result<MachineAnswer, Trouble> {
        self.post("/v1/machine/check", &MachineCheck { text: text.into() }, within)
    }
    pub fn send(&self, entries: &[MachineEntry]) -> Result<EntriesTaken, Trouble> {
        self.post("/v1/machine/entries", &entries, OTHERWISE)
    }
    pub fn report(&self, report: &MachineReport) -> Result<(), Trouble> {
        self.post("/v1/machine/report", report, OTHERWISE)
    }
    pub fn list(&self) -> Result<SignedList, Trouble> {
        read(
            self.agent
                .get(format!("{}/v1/machine/allow-list", self.server))
                .header("X-Harbor-Machine", &self.key)
                .config()
                .timeout_global(Some(OTHERWISE))
                .build()
                .call(),
        )
    }
}
