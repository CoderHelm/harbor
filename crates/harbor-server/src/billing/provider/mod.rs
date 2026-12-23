//! Payment providers. Each one is an adapter that turns what Harbor asks into the provider's
//! own calls. An adapter knows nothing of the database: it is given a question and gives an
//! answer, so on AWS it runs in a function outside the database's network.

mod adyen;
mod demo;
mod stripe;

pub use demo::sign as sign_demo_notice;

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::paying::Listed;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::app::App;
use crate::files::Files;
use crate::hosted::teams::paying::NO_KEYS;

/// The name of each setting, with the words for it.
pub type Fields = &'static [(&'static str, &'static str)];

/// The provider that takes no real money.
pub const PRETEND: &str = "demo";

const ONLY_PRETEND: &str = "The demo takes no real money, so only the pretend provider works in it. Your own Harbor can use the others.";

const NOT_YET: &str = "Payment providers are not switched on here yet. Cash, checks and wires can be written down.";

/// Why this Harbor may not use a provider, if it may not.
pub fn refused(app: &App, provider: &str) -> Option<&'static str> {
    match (&app.team, provider) {
        // Its people are being invented, in a database that nobody is in yet.
        (Some(team), PRETEND) if team.invents() => None,
        (Some(team), _) if team.tries_payments() => None,
        (Some(_), _) => Some(NOT_YET),
        (None, PRETEND) => None,
        (None, _) => app.place.is_some().then_some(ONLY_PRETEND),
    }
}

/// Where a question that brings a notice of the pretend provider has the key to check it with.
pub const PRETEND_KEY: &str = "pretend_key";

/// The adapters there are, with the settings each one needs besides its keys.
pub const PROVIDERS: &[(&str, &str, Fields)] =
    &[("adyen", "Adyen", &[("merchant_account", "Merchant account")]), (PRETEND, "Demo, with no real money", &[]), ("stripe", "Stripe", &[])];

/// What people call a provider.
pub fn name(id: &str) -> &str {
    if id == PRETEND { "The pretend provider" } else { PROVIDERS.iter().find(|p| p.0 == id).map_or(id, |p| p.1) }
}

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
    /// The team it is from, on a server with many. Written by the server and never by whoever asks.
    #[serde(default)]
    pub team: Option<Uuid>,
    /// The account that is claimed for this team. Its keys have to lead there and nowhere else.
    #[serde(default)]
    pub claimed: Option<Account>,
    pub what: What,
}

/// An account at a provider, by the provider's own name for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub reference: String,
    pub live: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Charge(Charge),
    /// What became of a charge nobody heard back about.
    ChargeState(Charge),
    /// Looks for a charge without sending it again, whatever its age.
    FindCharge(Charge),
    Refund(Refund),
    RefundState(Refund),
    FindRefund(Refund),
    /// The provider's own page for storing a way to pay.
    StorePage(StorePage),
    /// The provider's own page for paying one amount.
    PayPage(PayPage),
    /// What became of such a page.
    PayPageState(PayPage),
    /// Closes such a page, and then asks what became of it.
    PayPageClose(PayPage),
    Payouts {
        since: NaiveDate,
        until: NaiveDate,
    },
    /// Asks whether the provider can still stop a charge nobody heard back about.
    Cancel(Charge),
    /// Which ways to pay the provider holds for some payers. Charges nothing.
    Look(Look),
    /// Whether the keys and the account work. Charges nothing.
    Works,
    /// A charge by whoever holds a card to the reader at the desk.
    DeskCharge(AtDesk),
    DeskState(AtDesk),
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
    /// Part of an agreed schedule, and not something charged on its own.
    #[serde(default)]
    pub scheduled: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AtDesk {
    pub device: String,
    pub charge: Charge,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Look {
    /// The references the provider knows the payers by.
    pub payers: Vec<String>,
    /// The club's other accounts with the provider, tried when the right one holds nothing.
    #[serde(default)]
    pub other_accounts: Vec<String>,
}

/// What a provider holds for one payer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Held {
    pub payer: String,
    pub account: String,
    pub methods: Vec<Listed>,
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

/// A page on which a payer pays one amount by themselves.
#[derive(Clone, Serialize, Deserialize)]
pub struct PayPage {
    /// The payment, which every notice about it names.
    pub reference: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub country: String,
    pub kind: String,
    pub return_url: String,
    pub opened_at: DateTime<Utc>,
    /// How the provider knows the page, once it does.
    pub page_ref: Option<String>,
}

impl PayPage {
    /// When the provider ends the page by itself. Harbor closes it long before that.
    pub fn ends_at(&self) -> DateTime<Utc> {
        self.opened_at + chrono::TimeDelta::hours(24)
    }
}

/// How a page to pay on stands at the provider.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageNow {
    Open,
    /// Somebody is paying, and it may still go either way.
    Paying,
    Done,
    Closed,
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
    /// Payers that are not in here have not been looked up yet.
    Held(Vec<Held>),
    Works {
        note: String,
        /// The account that the keys belong to.
        #[serde(default)]
        account: Option<Account>,
    },
    PageNow(PageNow),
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
    },
    /// The provider has never heard of it, so no money moved.
    Never,
    /// A card reader has it, and is not done.
    Begun,
    /// A card reader does not know it. It may never have begun, or the reader was reset after money moved.
    NotKnown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefundOutcome {
    /// The provider took the request, and says later what came of it.
    Accepted {
        provider_ref: String,
    },
    Done {
        provider_ref: String,
    },
    Failed {
        provider_ref: Option<String>,
        why: String,
    },
    Never,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    /// The same for every copy of the same notice.
    pub id: String,
    pub kind: String,
    pub about: About,
    /// What it says besides, for a payment another system made.
    #[serde(default)]
    pub seen: Seen,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    /// How the provider knows the payer.
    pub payer: Option<String>,
    /// `card` or `bank`.
    pub kind: Option<String>,
    /// The payment that a refund is for.
    pub payment_ref: Option<String>,
    pub amount_minor: Option<i64>,
    pub at: Option<DateTime<Utc>>,
    /// Taken without the payer being there. None when the notice does not say.
    pub on_file: Option<bool>,
    /// It does not say which account it is about.
    #[serde(default)]
    pub no_account: bool,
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
        /// `open`, `won` or `lost`. `back` when the money came back and the bank can still object,
        /// `lost_again` when it had come back before it was lost, or `ended` when only the time to
        /// answer is over.
        state: String,
        reason: Option<String>,
        #[serde(default)]
        code: Option<String>,
    },
    /// The payer or the bank questions a payment, and no money has left yet.
    Warned {
        payment_ref: String,
        /// `inquiry`, `fraud_report`, or `incoming` for a dispute or return that is on its way.
        kind: String,
        code: Option<String>,
        /// Until when the provider takes an answer.
        answer_by: Option<DateTime<Utc>>,
    },
    Stored {
        reference: Uuid,
        token: String,
        payer: Option<String>,
        kind: String,
        label: String,
        expires_on: Option<NaiveDate>,
        /// The same for everybody who pays with this bank account.
        #[serde(default)]
        same_account: Option<String>,
    },
    /// A stored way to pay that the provider no longer has.
    Gone {
        token: String,
        payer: Option<String>,
    },
    /// The network or the bank replaced a stored card, which keeps its reference.
    Renewed {
        token: String,
        label: Option<String>,
        last_four: Option<String>,
        expires_on: Option<NaiveDate>,
    },
    /// A bank says that the details of an account have changed, and still takes debits for a while.
    NewDetails {
        payment_ref: Option<String>,
        payer: Option<String>,
        code: String,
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
    /// The payment that was refunded or disputed, when the provider says so.
    #[serde(default)]
    pub payment_ref: Option<String>,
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
    /// For providers that sign notices about stored cards with a key of their own.
    #[serde(default)]
    pub token_secret: String,
    /// For providers that give reports to another key.
    #[serde(default)]
    pub report_key: String,
}

/// What an adapter has to be able to do.
pub(crate) trait Provider {
    async fn charge(&self, charge: &Charge) -> Answer;
    async fn charge_state(&self, charge: &Charge) -> Answer;
    async fn refund(&self, refund: &Refund) -> Answer;
    async fn refund_state(&self, refund: &Refund) -> Answer;
    async fn find_charge(&self, _: &Charge) -> Answer {
        cannot_look()
    }
    async fn find_refund(&self, _: &Refund) -> Answer {
        cannot_look()
    }
    async fn store_page(&self, page: &StorePage) -> Answer;
    async fn pay_page(&self, page: &PayPage) -> Answer;
    async fn pay_page_state(&self, page: &PayPage) -> Answer;
    async fn pay_page_close(&self, page: &PayPage) -> Answer;
    async fn payouts(&self, since: NaiveDate, until: NaiveDate) -> Answer;
    /// Checks the signature, then reads the notice. `Refused` when the signature is not right.
    async fn notice(&self, headers: &HashMap<String, String>, body: &[u8]) -> Answer;

    async fn cancel(&self, _: &Charge) -> Answer {
        cannot()
    }
    async fn look(&self, _: &Look) -> Answer {
        cannot()
    }
    async fn works(&self) -> Answer {
        cannot()
    }
    async fn desk_charge(&self, _: &AtDesk) -> Answer {
        cannot()
    }
    async fn desk_state(&self, _: &AtDesk) -> Answer {
        cannot()
    }

    async fn ask(&self, what: &What) -> Answer {
        match what {
            What::Charge(c) => self.charge(c).await,
            What::ChargeState(c) => self.charge_state(c).await,
            What::FindCharge(c) => self.find_charge(c).await,
            What::FindRefund(r) => self.find_refund(r).await,
            What::Refund(r) => self.refund(r).await,
            What::RefundState(r) => self.refund_state(r).await,
            What::StorePage(p) => self.store_page(p).await,
            What::PayPage(p) => self.pay_page(p).await,
            What::PayPageState(p) => self.pay_page_state(p).await,
            What::PayPageClose(p) => self.pay_page_close(p).await,
            What::Payouts { since, until } => self.payouts(*since, *until).await,
            What::Cancel(c) => self.cancel(c).await,
            What::Look(l) => self.look(l).await,
            What::Works => self.works().await,
            What::DeskCharge(d) => self.desk_charge(d).await,
            What::DeskState(d) => self.desk_state(d).await,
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

fn cannot_look() -> Answer {
    Answer::Unknown { why: "This provider cannot be asked without the risk of sending it again. Look for it in the provider's own pages.".into() }
}

fn cannot() -> Answer {
    Answer::Refused { why: "This payment provider cannot do that.".into() }
}

/// How long the same charge may be sent again under its key. Providers forget keys after some
/// days, the soonest after one, and a charge sent then would be taken a second time.
pub const KEYS_LAST: chrono::TimeDelta = chrono::TimeDelta::hours(20);

/// For this long a payment can still be on its way to a card reader.
pub const READER_HEARS: chrono::TimeDelta = chrono::TimeDelta::minutes(5);

const DESK_WAITS: chrono::TimeDelta = chrono::TimeDelta::minutes(2);

impl What {
    /// Whether this asks what became of money that may have moved already.
    pub fn only_asks(&self) -> bool {
        matches!(
            self,
            What::ChargeState(_)
                | What::RefundState(_)
                | What::FindCharge(_)
                | What::FindRefund(_)
                | What::DeskState(_)
                | What::PayPageState(_)
                | What::PayPageClose(_)
        )
    }
}

/// What to ask in place of a question that waited too long on its way.
fn in_time(what: &What) -> What {
    match what {
        What::Charge(c) if Utc::now() - c.asked_at > KEYS_LAST => What::ChargeState(c.clone()),
        What::Refund(r) if Utc::now() - r.asked_at > KEYS_LAST => What::RefundState(r.clone()),
        // Nobody stands at a reader for long, so a late question must not start a payment there.
        What::DeskCharge(d) if Utc::now() - d.charge.asked_at > DESK_WAITS => What::DeskState(d.clone()),
        other => other.clone(),
    }
}

/// Puts a question to its provider. An unclear answer to a charge or refund is followed up
/// by asking what became of it. It is never guessed.
///
/// A question that is refused, such as for want of a key, leaves the money where it may be.
pub async fn answer(files: &Files, keys: Option<&Keys>, ask: &Ask) -> Answer {
    let ask = &Ask { what: in_time(&ask.what), ..ask.clone() };
    match asked(files, keys, ask).await {
        Answer::Refused { why } if ask.what.only_asks() => Answer::Unknown { why },
        other => other,
    }
}

async fn asked(files: &Files, keys: Option<&Keys>, ask: &Ask) -> Answer {
    let first = once(files, keys, ask).await;
    let again = match (&first, &ask.what) {
        (Answer::Unknown { .. }, What::Charge(c)) => What::ChargeState(c.clone()),
        (Answer::Unknown { .. }, What::Refund(r)) => What::RefundState(r.clone()),
        (Answer::Unknown { .. }, What::DeskCharge(d)) => What::DeskState(d.clone()),
        _ => return first,
    };
    if ask.provider == "demo" {
        return first;
    }
    let mut last = first;
    for wait in [2, 6] {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        match once(files, keys, &Ask { what: again.clone(), ..ask.clone() }).await {
            Answer::Unknown { why } | Answer::Refused { why } => last = Answer::Unknown { why },
            Answer::Charge(Outcome::Begun) => last = Answer::Charge(Outcome::Begun),
            clear => return clear,
        }
    }
    last
}

/// Each provider is boxed, so that what waits for an answer is no larger for having several.
async fn once(files: &Files, keys: Option<&Keys>, ask: &Ask) -> Answer {
    let keys = keys.filter(|k| !k.api_key.is_empty()).cloned();
    // A team is asked for only at the account that is claimed for it. Its keys are tried before there is a claim.
    let own = |account: &Account| ask.team.is_none() || matches!(ask.what, What::Works) || ask.claimed.as_ref() == Some(account);
    match ask.provider.as_str() {
        "demo" => {
            let key = ask.settings.get(PRETEND_KEY).and_then(Value::as_str).unwrap_or_default();
            Box::pin(demo::Demo { files, key }.ask(&ask.what)).await
        }
        "adyen" => match (keys.or_else(|| pretend_keys(ask)), adyen::Place::read(&ask.settings)) {
            (Some(_), Some(place)) if !own(&place.account()) => not_claimed(),
            (Some(keys), Some(place)) => Box::pin(adyen::Adyen { keys, http: http(), place, team: ask.team }.ask(&ask.what)).await,
            (None, _) => no_keys(ask),
            (_, None) => Answer::Refused { why: "The merchant account is missing, or the prefix of the live address is not right.".into() },
        },
        "stripe" => match keys.or_else(|| pretend_keys(ask)) {
            Some(keys) => {
                let stripe =
                    stripe::Stripe { keys, http: http(), host: pretend_host(&ask.settings).unwrap_or_else(|| stripe::HOST.into()), team: ask.team.is_some() };
                if ask.team.is_some() && !matches!(ask.what, What::Works) {
                    match stripe.account().await {
                        Ok(account) if own(&account) => {}
                        Ok(_) => return not_claimed(),
                        // Nothing was asked for yet, so nothing can have been done.
                        Err(Answer::Unknown { why }) if !ask.what.only_asks() && !matches!(ask.what, What::Notice { .. }) => return Answer::Refused { why },
                        Err(answer) => return answer,
                    }
                }
                Box::pin(stripe.ask(&ask.what)).await
            }
            None => no_keys(ask),
        },
        other => Answer::Refused { why: format!("There is no payment provider called {other}.") },
    }
}

fn not_claimed() -> Answer {
    Answer::Refused { why: "These keys belong to another account than the one that was tried. Try the connection again.".into() }
}

fn no_keys(ask: &Ask) -> Answer {
    Answer::Refused { why: if ask.team.is_some() { NO_KEYS.into() } else { format!("No keys are stored under the name {}.", ask.key_name) } }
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
    /// It said that the same request may work a little later.
    retry: bool,
}

/// A stand-in for a provider on this machine, for tests. A built release has none.
fn pretend_host(settings: &Value) -> Option<String> {
    text(settings, "/test_host").filter(|h| cfg!(debug_assertions) && h.starts_with("http://127.0.0.1:"))
}

/// The keys of a team are never in its settings, not even in a test.
fn pretend_keys(ask: &Ask) -> Option<Keys> {
    pretend_host(&ask.settings).filter(|_| ask.team.is_none())?;
    serde_json::from_value(ask.settings.get("test_keys")?.clone()).ok()
}

/// Whether an address belongs to a payment provider. Nothing else is ever called with a key.
fn known(url: &reqwest::Url) -> bool {
    const HOSTS: &[&str] = &["api.stripe.com", "checkout-test.adyen.com", "ca-test.adyen.com", "ca-live.adyen.com", "device-api-test.adyen.com"];
    let host = url.host_str().unwrap_or_default();
    let ours = HOSTS.contains(&host)
        || host.ends_with("-checkout-live.adyenpayments.com")
        || (host.starts_with("device-api-live") && host.ends_with(".adyen.com") && host.matches('.').count() == 2);
    (url.scheme() == "https" && url.port().is_none() && ours) || (cfg!(debug_assertions) && host == "127.0.0.1")
}

async fn reply(request: reqwest::RequestBuilder) -> Result<reqwest::Response, Answer> {
    let (client, request) = request.build_split();
    let request = request.map_err(|_| Answer::Refused { why: "The request could not be written.".into() })?;
    if !known(request.url()) {
        return Err(Answer::Refused { why: "This address does not belong to a payment provider.".into() });
    }
    client.execute(request).await.map_err(unheard)
}

fn unheard(e: reqwest::Error) -> Answer {
    Answer::Unknown { why: if e.is_timeout() { "The provider did not answer in time.".into() } else { "The provider could not be reached.".into() } }
}

/// The most a report may weigh.
const REPORT: usize = 64 * 1024 * 1024;

/// Fetches a file as it is.
async fn fetch(request: reqwest::RequestBuilder) -> Result<Vec<u8>, Answer> {
    let mut reply = reply(request).await?;
    match reply.status().as_u16() {
        200 => {}
        status @ (401 | 403 | 404) => return Err(Answer::Refused { why: format!("The provider would not give the report. It answered {status}.") }),
        status => return Err(Answer::Unknown { why: format!("The provider answered {status}.") }),
    }
    let mut out = Vec::new();
    while let Some(part) = reply.chunk().await.map_err(unheard)? {
        out.extend_from_slice(&part);
        if out.len() > REPORT {
            return Err(Answer::Refused { why: "The report is too large to read.".into() });
        }
    }
    Ok(out)
}

/// Sends a request. No reply, or one that breaks off, is an unknown and never a no.
async fn send(request: reqwest::RequestBuilder) -> Result<Reply, Answer> {
    let reply = reply(request).await?;
    let status = reply.status().as_u16();
    let retry = reply.headers().get("transient-error").is_some_and(|v| v == "true");
    let text = reply.text().await.map_err(unheard)?;
    Ok(Reply { status, body: serde_json::from_str(&text).unwrap_or(Value::Null), retry })
}

/// Compares in the same time whatever is given, so a signature cannot be found letter by letter.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// What a bank account is known by here, so that its number is kept nowhere.
fn account_print(key: &str, parts: &[&str]) -> String {
    hex::encode(hmac_sha256(key.as_bytes(), parts.join("\n").as_bytes()))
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
            scheduled: false,
        };
        assert!(matches!(in_time(&What::Charge(charge(1))), What::Charge(_)));
        assert!(matches!(in_time(&What::Charge(charge(21))), What::ChargeState(_)));
        let desk = |hours| What::DeskCharge(AtDesk { device: "S1".into(), charge: charge(hours) });
        assert!(matches!(in_time(&desk(0)), What::DeskCharge(_)));
        assert!(matches!(in_time(&desk(1)), What::DeskState(_)));
    }

    #[test]
    fn a_key_is_only_ever_sent_to_a_provider() {
        let ok = |url: &str| known(&url.parse().unwrap());
        for good in [
            "https://api.stripe.com/v1/x",
            "https://checkout-test.adyen.com/v72/payments",
            "https://1797a841fbb37ca7-Tidewater-checkout-live.adyenpayments.com/checkout/v72/payments",
            "https://device-api-live-us.adyen.com/v1",
        ] {
            assert!(ok(good), "{good}");
        }
        for bad in [
            "http://api.stripe.com/v1/x",
            "https://api.stripe.com.example.com/",
            "https://example.com/?https://api.stripe.com",
            "https://checkout-test.adyen.com:8443/v72",
            "https://device-api-live.example.com.adyen.com/",
            "https://x-checkout-live.adyenpayments.com.example.com/",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }
}
