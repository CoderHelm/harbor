//! Payment providers. Each one is an adapter that turns what Harbor asks into the provider's
//! own calls. An adapter knows nothing of the database: it is given a question and gives an
//! answer, so on AWS it runs in a function outside the database's network.

mod demo;
mod stripe;

pub use demo::sign as sign_demo_notice;

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::app::App;
use crate::files::Files;

/// The name of each setting, with the words for it.
pub type Fields = &'static [(&'static str, &'static str)];

/// The provider that takes no real money.
pub const PRETEND: &str = "demo";

const ONLY_PRETEND: &str = "The demo takes no real money, so only the pretend provider works in it. Your own Harbor can use the others.";

const NOT_YET: &str = "Payment providers are not switched on here yet. Cash, checks and wires can be written down.";

/// Why this Harbor may not use a provider, if it may not.
pub fn refused(app: &App, provider: &str) -> Option<&'static str> {
    match provider {
        _ if app.team.is_some() => Some(NOT_YET),
        PRETEND => None,
        _ => app.place.is_some().then_some(ONLY_PRETEND),
    }
}

/// Where a question that brings a notice of the pretend provider has the key to check it with.
pub const PRETEND_KEY: &str = "pretend_key";

/// The adapters there are, with the settings each one needs besides its keys.
pub const PROVIDERS: &[(&str, &str, Fields)] = &[(PRETEND, "Demo, with no real money", &[]), ("stripe", "Stripe", &[])];

/// A question for a provider. `reference` is always Harbor's own id for the thing, and is
/// also the key that makes the provider do it once however often it is asked.
#[derive(Clone, Serialize, Deserialize)]
pub struct Ask {
    pub id: Uuid,
    pub provider_account: Uuid,
    pub provider: String,
    pub key_name: String,
    #[serde(default)]
    pub settings: Value,
    pub what: What,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Charge(Charge),
    /// What became of a charge nobody heard back about.
    ChargeState(Charge),
    Refund(Refund),
    RefundState(Refund),
    /// The provider's own page for storing a way to pay.
    StorePage(StorePage),
    Payouts {
        since: NaiveDate,
        until: NaiveDate,
    },
    /// Something the provider sent. The signature has not been checked yet.
    Notice {
        headers: HashMap<String, String>,
        /// The exact bytes, in base64.
        body: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Charge {
    pub reference: Uuid,
    pub token: String,
    pub payer: Option<String>,
    pub amount_minor: i64,
    pub currency: String,
    /// `card` or `bank`.
    pub kind: String,
    pub asked_at: DateTime<Utc>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Refund {
    pub reference: Uuid,
    pub payment_ref: String,
    pub amount_minor: i64,
    pub currency: String,
    pub asked_at: DateTime<Utc>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct StorePage {
    pub reference: Uuid,
    /// How the provider knows this payer, once it does.
    pub payer: Option<String>,
    /// Harbor's own id for the payer, which says nothing about who they are.
    pub account: Uuid,
    pub currency: String,
    pub country: String,
    /// `card` or `bank`.
    pub kind: String,
    pub return_url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Charge(Outcome),
    Refund(RefundOutcome),
    Page {
        url: String,
        provider_ref: String,
    },
    Payouts(Vec<Payout>),
    Notices(Vec<Notice>),
    /// The question itself could not be asked, such as with a key that is wrong. Nothing was done.
    Refused {
        why: String,
    },
    /// No answer, or one that does not say. It may or may not have been done.
    Unknown {
        why: String,
    },
}

/// What became of a charge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Paid {
        provider_ref: String,
        amount_minor: i64,
        currency: String,
    },
    /// A bank payment that takes days.
    Pending {
        provider_ref: String,
    },
    Declined {
        provider_ref: Option<String>,
        code: String,
        text: String,
        try_again: bool,
    },
    /// The provider has never heard of it, so no money moved.
    Never,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefundOutcome {
    Done { provider_ref: String },
    Failed { provider_ref: Option<String>, why: String },
    Never,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    /// The same for every copy of the same notice.
    pub id: String,
    pub kind: String,
    pub about: About,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum About {
    Charge {
        reference: Option<Uuid>,
        provider_ref: String,
        outcome: Outcome,
    },
    Refund {
        reference: Option<Uuid>,
        provider_ref: String,
        outcome: RefundOutcome,
    },
    Dispute {
        payment_ref: String,
        provider_ref: String,
        amount_minor: i64,
        /// `open`, `won` or `lost`.
        state: String,
        reason: Option<String>,
    },
    Stored {
        reference: Uuid,
        token: String,
        payer: Option<String>,
        kind: String,
        label: String,
        expires_on: Option<NaiveDate>,
    },
    /// A payout is ready to be matched.
    PayoutReady,
    Payouts(Vec<Payout>),
    /// Nothing Harbor needs to act on.
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Payout {
    pub provider_ref: String,
    pub arrived_on: NaiveDate,
    pub net_minor: i64,
    pub currency: String,
    pub lines: Vec<PayoutLine>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PayoutLine {
    pub line_ref: String,
    /// `payment`, `refund`, `dispute`, `fee` or `other`.
    pub kind: String,
    /// The payment, refund or dispute the line is for.
    pub provider_ref: Option<String>,
    /// What it added to the payout before fees. Negative for a refund.
    pub gross_minor: i64,
    pub fee_minor: i64,
}

/// The secrets of one provider account.
#[derive(Clone, Default, Deserialize)]
pub struct Keys {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub notice_secret: String,
}

/// What an adapter has to be able to do.
pub(crate) trait Provider {
    async fn charge(&self, charge: &Charge) -> Answer;
    async fn charge_state(&self, charge: &Charge) -> Answer;
    async fn refund(&self, refund: &Refund) -> Answer;
    async fn refund_state(&self, refund: &Refund) -> Answer;
    async fn store_page(&self, page: &StorePage) -> Answer;
    async fn payouts(&self, since: NaiveDate, until: NaiveDate) -> Answer;
    /// Checks the signature, then reads the notice. `Refused` when the signature is not right.
    async fn notice(&self, headers: &HashMap<String, String>, body: &[u8]) -> Answer;

    async fn ask(&self, what: &What) -> Answer {
        match what {
            What::Charge(c) => self.charge(c).await,
            What::ChargeState(c) => self.charge_state(c).await,
            What::Refund(r) => self.refund(r).await,
            What::RefundState(r) => self.refund_state(r).await,
            What::StorePage(p) => self.store_page(p).await,
            What::Payouts { since, until } => self.payouts(*since, *until).await,
            What::Notice { headers, body } => {
                use base64::Engine;
                match base64::prelude::BASE64_STANDARD.decode(body) {
                    Ok(bytes) => self.notice(headers, &bytes).await,
                    Err(_) => Answer::Refused { why: "The notice could not be read.".into() },
                }
            }
        }
    }
}

/// How long the same charge may be sent again under its key. Providers forget keys after some
/// days, the soonest after one, and a charge sent then would be taken a second time.
pub const KEYS_LAST: chrono::TimeDelta = chrono::TimeDelta::hours(20);

/// What to ask in place of a question that waited too long on its way.
fn in_time(what: &What) -> What {
    match what {
        What::Charge(c) if Utc::now() - c.asked_at > KEYS_LAST => What::ChargeState(c.clone()),
        What::Refund(r) if Utc::now() - r.asked_at > KEYS_LAST => What::RefundState(r.clone()),
        other => other.clone(),
    }
}

/// Puts a question to its provider. An unclear answer to a charge or refund is followed up
/// by asking what became of it. It is never guessed.
pub async fn answer(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask) -> Answer {
    let ask = &Ask { what: in_time(&ask.what), ..ask.clone() };
    let first = once(files, keys, ask).await;
    let again = match (&first, &ask.what) {
        (Answer::Unknown { .. }, What::Charge(c)) => What::ChargeState(c.clone()),
        (Answer::Unknown { .. }, What::Refund(r)) => What::RefundState(r.clone()),
        _ => return first,
    };
    if ask.provider == "demo" {
        return first;
    }
    let mut last = first;
    for wait in [2, 6] {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        last = once(files, keys, &Ask { what: again.clone(), ..ask.clone() }).await;
        if !matches!(last, Answer::Unknown { .. }) {
            break;
        }
    }
    last
}

async fn once(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask) -> Answer {
    let with_keys = |name: &str| keys.get(name).filter(|k| !k.api_key.is_empty()).cloned();
    match ask.provider.as_str() {
        "demo" => demo::Demo { files, key: ask.settings.get(PRETEND_KEY).and_then(Value::as_str).unwrap_or_default() }.ask(&ask.what).await,
        "stripe" => match with_keys(&ask.key_name) {
            Some(keys) => stripe::Stripe { keys, http: http() }.ask(&ask.what).await,
            None => no_keys(&ask.key_name),
        },
        other => Answer::Refused { why: format!("There is no payment provider called {other}.") },
    }
}

fn no_keys(name: &str) -> Answer {
    Answer::Refused { why: format!("No keys are stored under the name {name}.") }
}

/// The keys on this machine: a file named by HARBOR_PAYMENT_KEYS, in the same shape as the secret on AWS.
pub fn local_keys() -> HashMap<String, Keys> {
    let Some(path) = std::env::var_os("HARBOR_PAYMENT_KEYS") else { return HashMap::new() };
    match std::fs::read(&path).map_err(anyhow::Error::from).and_then(|b| Ok(serde_json::from_slice(&b)?)) {
        Ok(keys) => keys,
        Err(e) => {
            tracing::error!(error = %e, "the file of payment keys could not be read");
            HashMap::new()
        }
    }
}

fn http() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(40))
                .connect_timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default()
        })
        .clone()
}

/// A provider's reply: its status and its JSON.
struct Reply {
    status: u16,
    body: Value,
}

/// Sends a request. No reply, or one that breaks off, is an unknown and never a no.
async fn send(request: reqwest::RequestBuilder) -> Result<Reply, Answer> {
    let unknown = |e: reqwest::Error| Answer::Unknown {
        why: if e.is_timeout() { "The provider did not answer in time.".into() } else { "The provider could not be reached.".into() },
    };
    let reply = request.send().await.map_err(unknown)?;
    let status = reply.status().as_u16();
    let text = reply.text().await.map_err(unknown)?;
    Ok(Reply { status, body: serde_json::from_str(&text).unwrap_or(Value::Null) })
}

/// Compares in the same time whatever is given, so a signature cannot be found letter by letter.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn hmac_sha256(key: &[u8], text: &[u8]) -> Vec<u8> {
    use hmac::{KeyInit, Mac};
    let Ok(mut mac) = hmac::Hmac::<sha2::Sha256>::new_from_slice(key) else { return Vec::new() };
    mac.update(text);
    mac.finalize().into_bytes().to_vec()
}

fn text(v: &Value, path: &str) -> Option<String> {
    v.pointer(path).and_then(Value::as_str).filter(|t| !t.is_empty()).map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_charge_that_waited_too_long_is_only_looked_up() {
        let charge = |hours| Charge {
            reference: Uuid::nil(),
            token: "tok".into(),
            payer: None,
            amount_minor: 100,
            currency: "USD".into(),
            kind: "card".into(),
            asked_at: Utc::now() - chrono::TimeDelta::hours(hours),
        };
        assert!(matches!(in_time(&What::Charge(charge(1))), What::Charge(_)));
        assert!(matches!(in_time(&What::Charge(charge(21))), What::ChargeState(_)));
    }
}
