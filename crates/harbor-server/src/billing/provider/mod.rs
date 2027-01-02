//! Payment providers. Each one is an adapter that turns what Harbor asks into the provider's
//! own calls. An adapter knows nothing of the database: it is given a question and gives an
//! answer, so on AWS it runs in a function outside the database's network.

mod adyen;
mod demo;
mod stripe;

pub(crate) use stripe::EVENTS as STRIPE_EVENTS;

pub use demo::sign as sign_demo_notice;

use std::collections::{BTreeMap, HashMap};
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use harbor_core::paying::Listed;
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
    match (&app.team, provider) {
        // Its people are being invented, in a database that nobody is in yet.
        (Some(team), PRETEND) if team.invents() => None,
        (Some(_), _) => Some(NOT_YET),
        (None, PRETEND) => None,
        (None, _) => app.place.is_some().then_some(ONLY_PRETEND),
    }
}

/// The setting that holds the merchant accounts used before, with commas between them. Harbor writes it by itself.
pub const EARLIER: &str = "/earlier_accounts";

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
    pub what: What,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Charge(Charge),
    /// What became of a charge nobody heard back about.
    ChargeState(Charge),
    /// Looks for a charge without sending it, once it may no longer be taken.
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
    /// What the provider has said lately, by its own list. Charges nothing.
    Missed(Missed),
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

/// The signed notice of a report that was not at the provider's address. None while it still is not.
pub(super) fn report_again(settings: &Value, item: &Value) -> Option<What> {
    use base64::Engine;
    let place = adyen::Place::read(settings)?;
    place.report_named(text(item, "/reason")?.as_str())?;
    let body = serde_json::json!({ "notificationItems": [{ "NotificationRequestItem": item }] }).to_string();
    Some(What::Notice { headers: HashMap::new(), body: base64::prelude::BASE64_STANDARD.encode(body) })
}

/// Which payment a notice names.
enum Names {
    /// And whether a part of it names none.
    These(Vec<Uuid>, bool),
    /// A payment that is none of Harbor's, or no payment at all.
    Another,
    /// It does not say, but for the provider's own reference.
    Nobody(Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum May {
    Not,
    /// It names no payment, so it may be about this one.
    Be,
    Names,
}

impl Ask {
    /// What a notice says, before anybody knows whether it is real. Null when it is no notice of a provider.
    fn body(&self) -> Value {
        use base64::Engine;
        let What::Notice { body, .. } = &self.what else { return Value::Null };
        base64::prelude::BASE64_STANDARD.decode(body).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Which payment a notice names that nobody could read yet. Harbor gives every payment its own reference, and the provider
    /// repeats it.
    fn names(&self) -> Names {
        let body = self.body();
        let word = |v: &Value, path: &str| v.pointer(path).and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_owned);
        let ours = |said: Vec<String>| {
            let ids: Vec<Uuid> = said.iter().filter_map(|t| Uuid::try_parse(t).ok()).collect();
            if ids.is_empty() { Names::Another } else { Names::These(ids, false) }
        };
        if let Some(items) = body.get("notificationItems").and_then(Value::as_array) {
            let said: Vec<Option<String>> = items.iter().map(|i| word(i, "/NotificationRequestItem/merchantReference")).collect();
            let named: Vec<String> = said.iter().flatten().cloned().collect();
            return match ours(named) {
                names if said.iter().all(Option::is_some) => names,
                Names::These(ids, _) => Names::These(ids, true),
                _ => Names::Nobody(None),
            };
        }
        let (Some(kind), Some(object)) = (word(&body, "/type"), body.pointer("/data/object")) else { return Names::Another };
        if let Some(reference) = word(object, "/metadata/harbor_payment") {
            return ours(vec![reference]);
        }
        // Those of a payment always name it, and the others are about no payment.
        if ["payment_intent.", "checkout.", "payment_method.", "setup_intent.", "customer.", "payout."].iter().any(|k| kind.starts_with(k)) {
            return Names::Another;
        }
        Names::Nobody(word(object, "/payment_intent"))
    }

    /// What a notice that nobody could read yet may say about a payment.
    pub(super) fn says_of(&self, payment: Uuid, provider_ref: Option<&str>) -> May {
        match (self.names(), provider_ref) {
            (Names::These(ids, _), _) if ids.contains(&payment) => May::Names,
            (Names::These(_, true), _) => May::Be,
            (Names::These(..) | Names::Another, _) => May::Not,
            (Names::Nobody(Some(its)), Some(known)) if its == known => May::Names,
            (Names::Nobody(Some(_)), Some(_)) => May::Not,
            (Names::Nobody(_), _) => May::Be,
        }
    }

    /// Whether a notice is about a stored card, which Adyen signs with a key of its own. What it is counts and not whether that key
    /// is entered, since it is the missing one that has to be told.
    fn by_token_key(&self) -> bool {
        let body = self.body();
        self.provider == "adyen" && body.get("notificationItems").is_none() && body.get("type").is_some_and(Value::is_string)
    }

    /// What it was about, for whoever looks it up at the provider: a word and a reference, and nothing about a person.
    pub fn in_short(&self) -> Vec<(String, Option<String>)> {
        let one = |word: &str, reference: Option<String>| vec![(word.to_owned(), reference)];
        match &self.what {
            What::Charge(c) | What::ChargeState(c) | What::FindCharge(c) | What::Cancel(c) => one("payment", Some(c.reference.to_string())),
            What::DeskCharge(d) | What::DeskState(d) => one("payment", Some(d.charge.reference.to_string())),
            What::PayPage(p) | What::PayPageState(p) | What::PayPageClose(p) => one("payment", Some(p.reference.to_string())),
            What::Refund(r) | What::RefundState(r) | What::FindRefund(r) => one("refund", Some(r.payment_ref.clone())),
            What::Payouts { .. } => one("payout", None),
            What::StorePage(p) => one("stored card", Some(p.reference.to_string())),
            What::Look(_) | What::Works | What::Missed(_) => one("answer", None),
            What::Notice { .. } => {
                let body = self.body();
                // It may be made up, so only what looks like a word of a provider is taken.
                let word = |v: &Value, paths: &[&str]| {
                    let found = paths.iter().find_map(|p| v.pointer(p).and_then(Value::as_str).filter(|t| !t.is_empty()))?;
                    (found.len() <= 100 && found.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))).then(|| found.to_owned())
                };
                let of = |v: &Value, kind: &[&str], reference: &[&str]| (word(v, kind).unwrap_or_else(|| "notice".into()), word(v, reference));
                match body.get("notificationItems").and_then(Value::as_array).filter(|items| !items.is_empty()) {
                    Some(items) => items
                        .iter()
                        .take(100)
                        .map(|i| {
                            of(
                                i,
                                &["/NotificationRequestItem/eventCode"],
                                &["/NotificationRequestItem/originalReference", "/NotificationRequestItem/pspReference"],
                            )
                        })
                        .collect(),
                    None => vec![of(&body, &["/type"], &["/data/object/payment_intent", "/data/object/id", "/data/pspReference"])],
                }
            }
        }
    }
}

/// What is looked for in a provider's own list of news.
#[derive(Clone, Serialize, Deserialize)]
pub struct Missed {
    pub since: DateTime<Utc>,
    /// When it was asked. The next look begins there.
    pub until: DateTime<Utc>,
    /// The list was never read to its end before.
    pub first: bool,
    /// The ids of what has arrived already.
    pub known: Vec<String>,
    pub lists: Option<Lists>,
}

/// Disputes and fraud reports are also looked up themselves, since news is kept for a while only.
#[derive(Clone, Serialize, Deserialize)]
pub struct Lists {
    pub since: DateTime<Utc>,
    /// Disputes that have not ended here.
    pub open: Vec<String>,
}

/// The id of something that was looked up itself, and not in the news, begins with this.
pub const BY_LOOKING: &str = "look:";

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
    /// Nobody can begin to pay any more. Whoever began before may still confirm it with their bank.
    Closed,
    /// Closed, and the provider names no payment that could still arrive. It is waited for all the same.
    Ended,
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
    /// News from the provider's own list.
    Missed {
        news: Vec<Notice>,
        /// There was more than one look can read.
        more: bool,
        /// Why something could not be read.
        failed: Option<String>,
    },
    /// Payers that are not in here have not been looked up yet.
    Held(Vec<Held>),
    Works {
        note: String,
    },
    PageNow(PageNow),
    /// The question itself could not be asked, such as with a key that is wrong. Nothing was done.
    Refused {
        why: String,
        #[serde(default)]
        about: Whom,
    },
    /// No answer, or one that does not say. It may or may not have been done.
    Unknown {
        why: String,
    },
}

/// Whom a question was turned down for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Whom {
    /// The club: its key, or its account. It says nothing about the payer.
    Club,
    /// The payer: what the club holds for them is not there.
    Payer,
    /// One kind of payment or brand of card that the club's account does not take, while the others may well go through.
    Kind,
    /// Nobody can tell. One such answer stays with its payer, and several alike lie with the club.
    #[default]
    Odd,
}

impl Answer {
    pub fn refused(why: impl Into<String>) -> Answer {
        Answer::Refused { why: why.into(), about: Whom::Odd }
    }

    fn refused_club(why: impl Into<String>) -> Answer {
        Answer::Refused { why: why.into(), about: Whom::Club }
    }

    /// Why nothing was done, when the provider or Harbor itself turned a question down.
    pub fn turned_down(&self) -> Option<&str> {
        match self {
            Answer::Refused { why, .. } | Answer::Refund(RefundOutcome::Failed { provider_ref: None, why }) => Some(why),
            _ => None,
        }
    }

    /// What an answer says when the same was asked before. That a repeat was turned down says nothing of the first time.
    pub fn for_a_repeat(self) -> Answer {
        match self.turned_down() {
            Some(why) => Answer::Unknown { why: why.into() },
            None => self,
        }
    }

    /// What a question says that was asked because of a real notice. Whatever turned it down, the notice still waits to be read.
    fn for_a_notice(self) -> Answer {
        match self {
            Answer::Refused { why, .. } => Answer::Unknown { why },
            other => other,
        }
    }

    /// Whether it leaves open what became of the money.
    pub fn leaves_open(&self) -> bool {
        matches!(self, Answer::Unknown { .. } | Answer::Refused { .. } | Answer::Charge(Outcome::Begun | Outcome::NotKnown))
    }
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
}

/// In the code of a payment that was allowed and then could not be collected, after the bank's own code if there is one.
pub const CAPTURE_FAILED: &str = "capture_failed";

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
        /// answer is over. `answered` when the bank has the answer and has not decided. Without an
        /// amount that opens no dispute.
        state: String,
        reason: Option<String>,
        #[serde(default)]
        code: Option<String>,
        /// Until when the provider takes an answer, if it says so.
        #[serde(default)]
        answer_by: Option<DateTime<Utc>>,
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
        /// When the payer stored it, by the provider's clock.
        #[serde(default)]
        at: Option<DateTime<Utc>>,
        /// The one the provider itself uses first for this payer, if it says so.
        #[serde(default)]
        current: Option<String>,
    },
    /// A stored way to pay that the provider no longer has.
    Gone {
        token: String,
        payer: Option<String>,
    },
    /// A report that is not at the provider's own address. It is never fetched, and what the provider signed is kept until the
    /// address is right.
    ReportElsewhere {
        item: Value,
    },
    /// A payer stored a way to pay, and the provider has several for them and does not say which is the new one.
    WhichCard {
        reference: Uuid,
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
    /// A report of disputes. Each row is what a notice of its own said, or would have said.
    Disputes(Vec<Notice>),
    /// Nothing Harbor needs to act on.
    Other,
    /// Something Harbor does not know. It is kept, for a person to look at.
    Unknown,
}

/// The name of what a provider could not collect begins with this, and the reference of the payment follows.
pub const NOT_COLLECTED: &str = "capture:";

/// Why a payment is taken back when the provider had paid it out and never got the money itself. It can still come, and
/// nobody knows until when.
pub const MISSING: &str = "The money has not reached the provider.";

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
    /// The provider's own word for a fee.
    #[serde(default)]
    pub what: Option<String>,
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
    async fn store_page(&self, page: &StorePage) -> Answer;
    async fn pay_page(&self, page: &PayPage) -> Answer;
    async fn pay_page_state(&self, page: &PayPage) -> Answer;
    async fn pay_page_close(&self, page: &PayPage) -> Answer;
    async fn payouts(&self, since: NaiveDate, until: NaiveDate) -> Answer;
    /// Checks the signature, then reads the notice. `Refused` when the signature is not right.
    async fn notice(&self, headers: &HashMap<String, String>, body: &[u8]) -> Answer;

    /// Looks for a charge and never sends it.
    async fn find_charge(&self, _: &Charge) -> Answer {
        only_by_sending()
    }
    /// Looks for a refund and never sends it.
    async fn find_refund(&self, _: &Refund) -> Answer {
        only_by_sending()
    }
    async fn cancel(&self, _: &Charge) -> Answer {
        cannot()
    }
    async fn look(&self, _: &Look) -> Answer {
        cannot()
    }
    async fn works(&self) -> Answer {
        cannot()
    }
    async fn missed(&self, _: &Missed) -> Answer {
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
            What::Refund(r) => self.refund(r).await,
            What::RefundState(r) => self.refund_state(r).await,
            What::FindRefund(r) => self.find_refund(r).await,
            What::StorePage(p) => self.store_page(p).await,
            What::PayPage(p) => self.pay_page(p).await,
            What::PayPageState(p) => self.pay_page_state(p).await,
            What::PayPageClose(p) => self.pay_page_close(p).await,
            What::Payouts { since, until } => self.payouts(*since, *until).await,
            What::Cancel(c) => self.cancel(c).await,
            What::Look(l) => self.look(l).await,
            What::Works => self.works().await,
            What::Missed(m) => self.missed(m).await,
            What::DeskCharge(d) => self.desk_charge(d).await,
            What::DeskState(d) => self.desk_state(d).await,
            What::Notice { headers, body } => {
                use base64::Engine;
                match base64::prelude::BASE64_STANDARD.decode(body) {
                    Ok(bytes) => self.notice(headers, &bytes).await,
                    Err(_) => Answer::refused("The notice could not be read."),
                }
            }
        }
    }
}

fn only_by_sending() -> Answer {
    Answer::Unknown { why: "This provider can only be asked by sending the same once more, so it was not asked.".into() }
}

/// Whether a provider can look for a charge without sending it. A person looks at the others.
pub fn looks(provider: &str) -> bool {
    matches!(provider, PRETEND | "stripe")
}

fn cannot() -> Answer {
    Answer::refused("This payment provider cannot do that.")
}

/// How long the same charge may be sent again under its key. Providers forget keys after some
/// days, the soonest after one, and a charge sent then would be taken a second time.
pub const KEYS_LAST: chrono::TimeDelta = chrono::TimeDelta::hours(20);

/// For this long a question that was sent before can still arrive and move money.
const MAY_ARRIVE: chrono::TimeDelta = chrono::TimeDelta::hours(24);

/// For this long a payment can still be on its way to a card reader.
pub const READER_HEARS: chrono::TimeDelta = chrono::TimeDelta::minutes(5);

const DESK_WAITS: chrono::TimeDelta = chrono::TimeDelta::minutes(2);

/// Money that a question can move.
pub enum Moves<'a> {
    Charge(&'a Charge),
    Refund(&'a Refund),
    Nothing,
}

impl What {
    /// What can move because of this question, at any provider. Asking what became of something counts, since a provider
    /// may only be able to say it when the same is sent once more.
    pub fn moves(&self) -> Moves<'_> {
        match self {
            What::Charge(c) | What::ChargeState(c) => Moves::Charge(c),
            What::Refund(r) | What::RefundState(r) => Moves::Refund(r),
            What::FindCharge(_)
            | What::FindRefund(_)
            | What::Cancel(_)
            | What::Look(_)
            | What::Works
            | What::Missed(_)
            | What::Payouts { .. }
            | What::Notice { .. } => Moves::Nothing,
            // Only the person in front of the page or the reader pays there. A reader is asked once, minutes after the checks at most.
            What::StorePage(_) | What::PayPage(_) | What::PayPageState(_) | What::PayPageClose(_) | What::DeskCharge(_) | What::DeskState(_) => Moves::Nothing,
        }
    }

    /// The same question without anything that could move money.
    pub fn only_find(self) -> What {
        match self {
            What::Charge(c) | What::ChargeState(c) => What::FindCharge(c),
            What::Refund(r) | What::RefundState(r) => What::FindRefund(r),
            What::DeskCharge(d) => What::DeskState(d),
            other => other,
        }
    }

    /// The payment or refund that can move when this is asked now.
    fn can_move(&self) -> Option<Uuid> {
        let young = |asked_at| Utc::now() - asked_at < MAY_ARRIVE;
        match self {
            What::Charge(c) | What::ChargeState(c) if young(c.asked_at) => Some(c.reference),
            What::Refund(r) | What::RefundState(r) if young(r.asked_at) => Some(r.reference),
            What::DeskCharge(d) => Some(d.charge.reference),
            _ => None,
        }
    }

    /// The payment or refund this is about.
    pub fn of(&self) -> Option<Uuid> {
        match self {
            What::Charge(c) | What::ChargeState(c) | What::FindCharge(c) => Some(c.reference),
            What::Refund(r) | What::RefundState(r) | What::FindRefund(r) => Some(r.reference),
            What::DeskCharge(d) | What::DeskState(d) => Some(d.charge.reference),
            _ => None,
        }
    }

    /// Whether this asks what became of money that may have moved already.
    pub fn only_asks(&self) -> bool {
        matches!(
            self,
            What::ChargeState(_)
                | What::FindCharge(_)
                | What::RefundState(_)
                | What::FindRefund(_)
                | What::DeskState(_)
                | What::PayPageState(_)
                | What::PayPageClose(_)
        )
    }

    /// Whether this asks for money to move, for the first time as far as whoever asks knows.
    pub fn moves_money(&self) -> bool {
        matches!(self, What::Charge(_) | What::Refund(_) | What::DeskCharge(_))
    }

    /// The question to put when this one may have been put before.
    pub fn once_more(&self) -> What {
        match self {
            What::Charge(c) => What::ChargeState(c.clone()),
            What::Refund(r) => What::RefundState(r.clone()),
            What::DeskCharge(d) => What::DeskState(d.clone()),
            other => other.clone(),
        }
    }
}

/// What to ask in place of a question that waited too long on its way.
fn in_time(what: &What) -> What {
    let late = match what {
        What::Charge(c) => Utc::now() - c.asked_at > KEYS_LAST,
        What::Refund(r) => Utc::now() - r.asked_at > KEYS_LAST,
        // Nobody stands at a reader for long, so a late question must not start a payment there.
        What::DeskCharge(d) => Utc::now() - d.charge.asked_at > DESK_WAITS,
        _ => false,
    };
    if late { what.once_more() } else { what.clone() }
}

/// Puts a question to its provider. An unclear answer to a charge or refund is followed up
/// by asking what became of it. It is never guessed.
///
/// A question that is refused, such as for want of a key, leaves the money where it may be.
/// An error means that nothing was sent this time.
pub async fn answer(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask, gate: &Gate<'_>) -> anyhow::Result<Answer> {
    let ask = Ask { what: in_time(&ask.what), ..ask.clone() };
    // Its type ends here, so that the work around it does not grow with everything a provider's client is made of.
    let asked: Pin<Box<dyn Future<Output = anyhow::Result<Answer>> + Send + '_>> = Box::pin(asked(files, keys, &ask, gate));
    let said = asked.await;
    // A clear answer counts as being asked until it is recorded.
    if !said.as_ref().is_ok_and(|said| !settled(&ask.what, said).is_empty()) {
        gate.round_over(&ask.what).await;
    }
    said
}

/// How long the function that asks providers may run at most, as the template says it.
pub const ASKS_FOR: Duration = Duration::from_secs(240);

/// A question is certainly over this long after its mark was written.
const SURELY_OVER: chrono::TimeDelta = chrono::TimeDelta::minutes(5);

/// The queue brings a question back within this long after whoever asked it stopped halfway, or gives it up. One that was given
/// up comes back later than that and finds the mark that stops it.
const COMES_BACK: chrono::TimeDelta = chrono::TimeDelta::hours(2);

/// What every request that can move money goes through, so that none leaves once a person has stopped it.
///
/// Whoever asks writes "asking" and then reads "stopped". Whoever stops writes "stopped" and then reads "asking". The
/// store gives everybody the latest write, so at least one of the two always sees the other.
///
/// "asking" stays until the answer is recorded, since a payment that was taken looks open until then. It names the file
/// that is there for as long: first the question, which comes back when whoever asked it stopped halfway, then the answer.
/// Once nothing more is sent this time and there is no clear answer, it says that too.
pub struct Gate<'a> {
    marks: Option<(&'a Files, Uuid)>,
    /// Where what is owed can be read again before a question is repeated.
    app: Option<&'a App>,
    question: String,
    until: tokio::time::Instant,
    /// Something was sent that has no clear answer so far.
    out: AtomicBool,
}

/// Before the name of the question, in the mark of a round that is over.
const OVER: &str = "over ";

fn stopped(of: Uuid) -> String {
    format!("payments/stopped/{of}")
}

pub(super) fn question_file(ask: Uuid) -> String {
    format!("payments/asks/{ask}.json")
}

/// The same with what is known of it. The name of a notice says whose it is, so that those that wait are counted without reading them.
pub(super) fn file_of(ask: &Ask) -> String {
    if matches!(ask.what, What::Notice { .. }) { format!("{NOTICE}{}-{}.json", ask.provider_account, ask.id) } else { question_file(ask.id) }
}

pub(super) const NOTICE: &str = "payments/asks/notice-";
/// Asks the function that knows the keys whether an account has others by now. It has one name for each account, so they never pile up.
pub(super) const KEYS: &str = "payments/asks/keys-";
/// Where it is written down which keys were tried last, and by when it was stored, when that was.
pub(super) const TRIED: &str = "notices/keys/";

/// What such a file holds. No question has this shape, so nobody takes it for one.
#[derive(Serialize, Deserialize)]
pub(super) struct ComparesKeys {
    pub look: Ask,
}

/// The job for an answer, by whose it is.
pub(super) const HEARD: &str = "jobs/heard-";

pub(super) fn answer_file(answer: Uuid) -> String {
    format!("payments/answers/{answer}.json")
}

/// Which answer a file holds.
pub(super) fn answer_of(file: &str) -> Option<Uuid> {
    file.strip_prefix("payments/answers/")?.strip_suffix(".json")?.parse().ok()
}

/// The payments and refunds an answer says something certain about.
pub(super) fn settled(what: &What, said: &Answer) -> Vec<Uuid> {
    match said {
        Answer::Unknown { .. } | Answer::Charge(Outcome::Begun | Outcome::NotKnown) => Vec::new(),
        Answer::Notices(all) => all
            .iter()
            .filter_map(|n| match &n.about {
                About::Charge { reference, outcome: Outcome::Paid { .. } | Outcome::Pending { .. }, .. } => *reference,
                _ => None,
            })
            .collect(),
        _ => what.of().into_iter().collect(),
    }
}

impl<'a> Gate<'a> {
    /// For one question, which has to be over by `until`.
    pub fn new(files: &'a Files, ask: Uuid, until: tokio::time::Instant) -> Self {
        Gate { marks: Some((files, Uuid::now_v7())), app: None, question: question_file(ask), until, out: AtomicBool::new(false) }
    }

    /// For what stays in this program, where nothing waits that somebody could stop.
    pub fn open() -> Self {
        Gate { marks: None, app: None, question: String::new(), until: tokio::time::Instant::now() + ASKS_FOR, out: AtomicBool::new(false) }
    }

    /// Reads again what is owed before each time a question is repeated.
    pub(super) fn looking_again(self, app: &'a App) -> Self {
        Gate { app: Some(app), ..self }
    }

    /// Whether what was asked for already became wrong since. Then it is stopped for good.
    async fn became_wrong(&self, what: &What) -> anyhow::Result<bool> {
        match self.app {
            Some(app) if self.out.load(Ordering::Relaxed) => super::payments::became_wrong(app, what).await,
            _ => Ok(false),
        }
    }

    /// Whether this must not be sent any more. An error means that nobody knows, so then it is not sent either.
    async fn is_stopped(&self, what: &What, of: Uuid) -> anyhow::Result<bool> {
        let Some((files, run)) = self.marks else {
            let wrong = self.became_wrong(what).await?;
            self.out.store(true, Ordering::Relaxed);
            return Ok(wrong);
        };
        files.put(&format!("payments/asking/{of}/{run}"), self.question.clone().into_bytes()).await?;
        let seen = async { anyhow::Ok(files.get(&stopped(of)).await?.is_some() || self.became_wrong(what).await?) };
        let stopped = match seen.await {
            Ok(stopped) => stopped,
            Err(e) => {
                self.nothing_sent(of).await;
                return Err(e);
            }
        };
        let longest = Duration::from_secs(if matches!(what, What::DeskCharge(_)) { 180 } else { 100 });
        if !stopped && self.until.saturating_duration_since(tokio::time::Instant::now()) < longest {
            self.nothing_sent(of).await;
            anyhow::bail!("too little time is left to ask, so nothing was sent");
        }
        if stopped {
            self.nothing_sent(of).await;
        } else {
            self.out.store(true, Ordering::Relaxed);
        }
        Ok(stopped)
    }

    /// Takes the mark away, unless an earlier try may still be on its way. Without that it counts for five minutes.
    async fn nothing_sent(&self, of: Uuid) {
        if !self.out.load(Ordering::Relaxed) {
            self.forget(of).await;
        }
    }

    /// Nothing more is sent this time, and what was sent has no clear answer. When this cannot be written, the mark says
    /// for five minutes more that the provider is being asked.
    async fn round_over(&self, what: &What) {
        let (Some((files, run)), Some(of), true) = (self.marks, what.can_move(), self.out.load(Ordering::Relaxed)) else { return };
        if let Err(e) = files.put(&format!("payments/asking/{of}/{run}"), format!("{OVER}{}", self.question).into_bytes()).await {
            tracing::warn!(error = %e, "the mark of a question without an answer could not be closed");
        }
    }

    /// The answer is stored and waits to be recorded.
    pub async fn waits(&self, what: &What, said: &Answer, answer: Uuid) -> anyhow::Result<()> {
        let Some((files, run)) = self.marks else { return Ok(()) };
        for of in settled(what, said) {
            files.put(&format!("payments/asking/{of}/{run}"), answer_file(answer).into_bytes()).await?;
        }
        Ok(())
    }

    /// The answer was recorded right here.
    pub async fn recorded(&self, what: &What, said: &Answer) {
        for of in settled(what, said) {
            self.forget(of).await;
        }
    }

    async fn forget(&self, of: Uuid) {
        let Some((files, run)) = self.marks else { return };
        if let Err(e) = files.remove(&format!("payments/asking/{of}/{run}")).await {
            tracing::warn!(error = %e, "the mark of a question that is over could not be removed");
        }
    }
}

/// Writes the marks for an answer once more, since the bucket throws them away after 15 days and the answer stays as long as
/// it waits.
pub(super) async fn mark_again(files: &Files, what: &What, said: &Answer, answer: Uuid) -> anyhow::Result<()> {
    for of in settled(what, said) {
        files.put(&format!("payments/asking/{of}/{answer}"), answer_file(answer).into_bytes()).await?;
    }
    Ok(())
}

/// What the marks of a payment or refund say at a moment.
pub(super) struct Asked {
    /// The provider's answers that are there and not recorded yet.
    pub answers: Vec<Uuid>,
    /// It is being asked for, or the question that may have moved the money can still come back.
    pub open: bool,
    /// The last question about it was less than five minutes ago.
    pub lately: bool,
    /// Somebody may be asking for it at this moment, so more can leave without another look at the mark that stops it.
    pub now: bool,
    /// It was asked for at some time and did not get a clear answer then.
    pub ever: bool,
}

pub(super) async fn asked_for(files: &Files, of: Uuid, now: DateTime<Utc>) -> anyhow::Result<Asked> {
    let mut found = Asked { answers: Vec::new(), open: false, lately: false, now: false, ever: false };
    for asking in files.list(&format!("payments/asking/{of}")).await? {
        let Some(names) = files.get(&asking).await? else { continue };
        found.ever = true;
        let names = String::from_utf8(names)?;
        let (names, over) = names.strip_prefix(OVER).map_or((names.as_str(), false), |names| (names, true));
        let is_there = !names.is_empty() && files.stored_at(names).await?.is_some();
        if let Some(answer) = names.strip_prefix("payments/answers/").and_then(|a| a.strip_suffix(".json")) {
            let answer = answer.parse()?;
            if is_there && !found.answers.contains(&answer) {
                found.answers.push(answer);
            }
            continue;
        }
        let Some(at) = files.stored_at(&asking).await? else { continue };
        found.lately |= now - at < SURELY_OVER;
        found.open |= now - at < if is_there { COMES_BACK } else { SURELY_OVER };
        // Whoever stopped halfway sends nothing any more, and a question that comes back reads the mark that stops it.
        found.now |= !over && now - at < SURELY_OVER;
    }
    Ok(found)
}

/// Stops every question about a payment or refund for good, also those that wait somewhere. After this only its end is
/// looked for. Gives back what the marks say after that.
pub(super) async fn stop(files: &Files, of: Uuid) -> anyhow::Result<Asked> {
    let mark = stopped(of);
    files.put(&mark, Vec::new()).await?;
    let now = files.stored_at(&mark).await?.ok_or_else(|| anyhow::anyhow!("a mark that was just written is not there"))?;
    asked_for(files, of, now).await
}

/// Asks once. The second part says that somebody had stopped it, so that it was only looked for.
async fn through(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask, gate: &Gate<'_>) -> anyhow::Result<(Answer, bool)> {
    let Some(of) = ask.what.can_move() else { return Ok((read(files, keys, ask).await, false)) };
    let stopped = gate.is_stopped(&ask.what, of).await?;
    if stopped && matches!(ask.what, What::Charge(_)) && gate.marks.is_some() && !asked_for(files, of, Utc::now()).await?.ever {
        return Ok((Answer::refused(super::payments::STOPPED), true));
    }
    let said = if stopped { read(files, keys, &Ask { what: ask.what.clone().only_find(), ..ask.clone() }).await } else { read(files, keys, ask).await };
    Ok((said, stopped))
}

async fn read(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask) -> Answer {
    let said = once(files, keys, ask).await;
    let young = match &ask.what {
        What::FindCharge(c) => Utc::now() - c.asked_at < MAY_ARRIVE,
        What::FindRefund(r) => Utc::now() - r.asked_at < MAY_ARRIVE,
        _ => false,
    };
    match said {
        Answer::Charge(Outcome::Never) | Answer::Refund(RefundOutcome::Never) if young && ask.provider != PRETEND => {
            Answer::Unknown { why: "The provider does not have it, and the first question may still arrive there.".into() }
        }
        said if ask.what.only_asks() => said.for_a_repeat(),
        said => said,
    }
}

/// Forgets where money was asked for, once it is certain how that ended and nobody asks again.
pub async fn over(files: &Files, ask: &Ask, said: &Answer) -> anyhow::Result<()> {
    let ended = matches!(
        said,
        Answer::Charge(Outcome::Paid { .. } | Outcome::Declined { .. })
            | Answer::Refund(RefundOutcome::Done { .. } | RefundOutcome::Failed { provider_ref: Some(_), .. })
    );
    match &ask.what {
        What::Charge(Charge { reference, .. })
        | What::ChargeState(Charge { reference, .. })
        | What::FindCharge(Charge { reference, .. })
        | What::Refund(Refund { reference, .. })
        | What::RefundState(Refund { reference, .. })
        | What::FindRefund(Refund { reference, .. })
            if ended && ask.provider == "stripe" =>
        {
            files.remove(&stripe::place(*reference)).await
        }
        _ => Ok(()),
    }
}

async fn asked(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask, gate: &Gate<'_>) -> anyhow::Result<Answer> {
    let (first, stopped) = through(files, keys, ask, gate).await?;
    if stopped || !matches!(first, Answer::Unknown { .. }) || !ask.what.moves_money() || ask.provider == PRETEND {
        return Ok(first);
    }
    let again = ask.what.once_more();
    let mut last = first;
    for wait in [2, 6] {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        let (said, stopped) = match through(files, keys, &Ask { what: again.clone(), ..ask.clone() }, gate).await {
            Ok(said) => said,
            // Nothing more was sent, and the regular work asks again.
            Err(e) => {
                tracing::warn!(error = %e, "a question about money was not repeated");
                break;
            }
        };
        match said.for_a_repeat() {
            unclear @ (Answer::Unknown { .. } | Answer::Charge(Outcome::Begun)) => last = unclear,
            clear => return Ok(clear),
        }
        if stopped {
            break;
        }
    }
    Ok(last)
}

/// Each provider is boxed, so that what waits for an answer is no larger for having several.
async fn once(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask) -> Answer {
    match ask.provider.as_str() {
        "demo" => {
            let key = ask.settings.get(PRETEND_KEY).and_then(Value::as_str).unwrap_or_default();
            Box::pin(demo::Demo { files, key }.ask(&ask.what)).await
        }
        "adyen" => match (keys_of(keys, ask), adyen::Place::read(&ask.settings)) {
            (Some(keys), Some(place)) => Box::pin(adyen::Adyen { keys, http: http(), place }.ask(&ask.what)).await,
            (None, _) => no_keys(&ask.key_name),
            (_, None) => Answer::refused_club("The merchant account is missing, or the prefix of the live address is not right."),
        },
        "stripe" => match keys_of(keys, ask) {
            Some(keys) => {
                let host = pretend_host(&ask.settings).unwrap_or_else(|| stripe::HOST.into());
                Box::pin(stripe::Stripe { keys, http: http(), host, files, came_at: came_at(ask) }.ask(&ask.what)).await
            }
            None => no_keys(&ask.key_name),
        },
        other => Answer::refused_club(format!("There is no payment provider called {other}.")),
    }
}

impl Ask {
    /// Whether it was made so long ago that nobody asks it any more. The regular work asks a new question about every open
    /// payment, and a page or a cancellation is asked for anew by a person. A provider that forgot the key would make a second one.
    pub(super) fn is_over(&self, now: DateTime<Utc>) -> bool {
        let moves = matches!(
            self.what,
            What::Charge(_)
                | What::ChargeState(_)
                | What::Refund(_)
                | What::RefundState(_)
                | What::DeskCharge(_)
                | What::PayPage(_)
                | What::StorePage(_)
                | What::Cancel(_)
        );
        moves && now.timestamp() - came_at(self) > KEYS_LAST.num_seconds()
    }
}

fn keys_of(keys: &HashMap<String, Keys>, ask: &Ask) -> Option<Keys> {
    keys.get(&ask.key_name).filter(|k| !k.api_key.is_empty()).cloned().or_else(|| pretend_keys(&ask.settings))
}

/// When a question was made or Harbor was given a notice, in seconds. The id is made in that moment. It can be read much later,
/// and a notice is no older for that.
fn came_at(ask: &Ask) -> i64 {
    ask.id.get_timestamp().map_or_else(|| Utc::now().timestamp(), |t| i64::try_from(t.to_unix().0).unwrap_or(i64::MAX))
}

/// Tells one set of notice keys from another and gives none of them away.
fn print_of(keys: Option<&Keys>) -> String {
    let Some(k) = keys else { return "none".into() };
    hex::encode(hmac_sha256(k.notice_secret.as_bytes(), &[b"harbor notices ".as_slice(), k.token_secret.as_bytes()].concat()))[..16].into()
}

/// The same for all keys, since a notice that fits can wait for the key that its details are asked for with.
fn print_of_all(keys: Option<&Keys>) -> String {
    let Some(k) = keys else { return "none".into() };
    hex::encode(hmac_sha256(k.api_key.as_bytes(), format!("harbor keys {}\n{}", k.report_key, print_of(keys)).as_bytes()))[..16].into()
}

/// Where notices wait that could not be read with the keys there were: `<account>/<name of the keys>/<print of the keys>-<question>.json`.
/// Before the question stands `token-` for one that is signed with the key for stored cards, or the payment it names, `other-` for
/// one about another thing, and `open-` when it does not say. So nobody has to read thousands of them to find the ones that count.
pub(super) const UNREAD: &str = "notices/unread";
pub(super) const BY_TOKEN_KEY: &str = "-token-";
/// The same while that key is not entered.
pub(super) const NO_TOKEN_KEY: &str = "-nokey-";

/// The same from the name of its file. None when only the file can say.
pub(super) fn says_of_by_name(file: &str, payment: Uuid) -> Option<May> {
    let name = file.rsplit('/').next()?;
    let between = name.get(17..name.len().checked_sub(42)?)?;
    match between {
        "token" | "nokey" | "other" => Some(May::Not),
        id => Uuid::try_parse(id).ok().map(|id| if id == payment { May::Names } else { May::Not }),
    }
}

/// How many of them are kept for one account. Whoever knows the address of an account can send any number that is made up.
/// Each program that runs counts for itself, so there can be a few more.
pub(super) const KEEPS: usize = 20_000;

/// How long a count of them is good for. In between, what is stored is added to it.
const COUNTED_FOR: Duration = Duration::from_secs(300);

/// How long somebody looks for notices to read again after a question was answered.
pub(super) const LOOKS_FOR: Duration = Duration::from_secs(20);

/// What was stored so short a time ago is being tried.
pub(super) const TRIED_JUST_NOW: TimeDelta = TimeDelta::minutes(5);

/// The keys of an account are compared once in each of these.
pub(super) fn hour_of(at: DateTime<Utc>) -> i64 {
    at.timestamp() / 3600
}

/// Keeps a notice that was refused. Its provider was told that Harbor has it and does not send it again, and the reason can be
/// that Harbor had the wrong key. Anybody can send one that is made up, so it is read again only once the keys have changed.
/// When there is no more room the first ones stay.
pub(super) async fn keep_unread(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask) -> anyhow::Result<()> {
    static COUNTED: Mutex<BTreeMap<Uuid, (tokio::time::Instant, usize)>> = Mutex::new(BTreeMap::new());
    let account = ask.provider_account;
    let known = COUNTED.lock().ok().and_then(|c| c.get(&account).copied()).filter(|(at, _)| at.elapsed() < COUNTED_FOR);
    let (at, there) = match known {
        Some(counted) => counted,
        None => {
            let there = files.list_up_to(&format!("{UNREAD}/{account}"), KEEPS).await?.len();
            if there >= KEEPS {
                tracing::error!(%account, most = KEEPS, "too many notices fit no key, and no other is kept until there is room");
            }
            (tokio::time::Instant::now(), there)
        }
    };
    let room = there < KEEPS;
    if room {
        let its = keys_of(keys, ask);
        let with = print_of(its.as_ref());
        let between = match ask.names() {
            _ if ask.by_token_key() => if its.is_some_and(|k| !k.token_secret.is_empty()) { BY_TOKEN_KEY } else { NO_TOKEN_KEY }.to_owned(),
            Names::These(ids, false) if ids.len() == 1 => format!("-{}-", ids[0]),
            Names::Another => "-other-".into(),
            _ => "-open-".into(),
        };
        files.put(&format!("{UNREAD}/{account}/{}/{with}{between}{}.json", ask.key_name, ask.id), serde_json::to_vec(ask)?).await?;
    }
    if let Ok(mut counted) = COUNTED.lock() {
        // Others may have stored some at the same moment.
        let now = counted.get(&account).filter(|c| c.0 == at).map_or(there, |c| c.1);
        counted.insert(account, (at, now + usize::from(room)));
    }
    Ok(())
}

/// Where it is written with which keys the notices of an account were last looked for.
fn seen_by(ask: &Ask) -> String {
    format!("{TRIED}{}", ask.provider_account)
}

fn names_of(keys: &HashMap<String, Keys>, ask: &Ask) -> String {
    let its = keys_of(keys, ask);
    format!("{} {} {} ", ask.key_name, print_of(its.as_ref()), print_of_all(its.as_ref()))
}

/// Stands for keys that are none of those before, so that everything that waits is tried once more.
const SEVERAL: &str = "several ";

/// Writes down that a notice waits although these keys were tried, so that it goes back once there are others. The rest that waits
/// may have been tried with others, and then no keys count as tried.
pub(super) async fn tried_with(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask) -> anyhow::Result<()> {
    let (seen, with) = (seen_by(ask), names_of(keys, ask));
    match files.get(&seen).await? {
        Some(before) if before.starts_with(with.as_bytes()) || before == SEVERAL.as_bytes() => Ok(()),
        Some(_) => files.put(&seen, SEVERAL.into()).await,
        None => files.put(&seen, with.into_bytes()).await,
    }
}

/// Puts the notices of an account back that were refused with other keys than there are now, or whose details were. Whatever is left
/// when time runs out is put back with the next question.
pub(super) async fn read_again(files: &Files, keys: &HashMap<String, Keys>, ask: &Ask) -> anyhow::Result<()> {
    let (now, seen) = (print_of(keys_of(keys, ask).as_ref()), seen_by(ask));
    // One that was being refused while the keys changed is stored a moment later, so it is looked for once more in the next hour.
    let with = names_of(keys, ask);
    let looked = format!("{with}{}", hour_of(Utc::now()));
    let before = files.get(&seen).await?.unwrap_or_default();
    if before == looked.as_bytes() {
        return Ok(());
    }
    let changed = !before.starts_with(with.as_bytes());
    if changed {
        let (its, moment) = (format!("{NOTICE}{}-", ask.provider_account), Utc::now() - TRIED_JUST_NOW);
        for (file, _) in files.list_with_times("payments/asks").await?.into_iter().filter(|(file, stored)| file.starts_with(&its) && *stored < moment) {
            files.store_again(&file).await?;
        }
    }
    // Several can be stored at the same moment, so there may be a few more than are kept.
    let mut unread = files.list_up_to(&format!("{UNREAD}/{}", ask.provider_account), 2 * KEEPS).await?;
    unread.sort_by_key(|file| super::waiting_work::made(file));
    for file in unread.iter().filter(|file| file.rsplit('/').next().is_some_and(|name| !name.starts_with(&now))) {
        let Some(bytes) = files.get(file).await? else { continue };
        let Ok(mut notice) = serde_json::from_slice::<Ask>(&bytes) else { continue };
        notice.key_name.clone_from(&ask.key_name);
        notice.settings.clone_from(&ask.settings);
        // Stored first, so that one that is stopped here comes twice and not never.
        files.put(&file_of(&notice), serde_json::to_vec(&notice)?).await?;
        files.remove(file).await?;
    }
    files.put(&seen, looked.into_bytes()).await
}

fn no_keys(name: &str) -> Answer {
    Answer::refused_club(format!("No keys are stored under the name {name}, or the secret they are in does not have the shape the docs show."))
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

fn pretend_keys(settings: &Value) -> Option<Keys> {
    pretend_host(settings)?;
    serde_json::from_value(settings.get("test_keys")?.clone()).ok()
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
    let request = request.map_err(|_| Answer::refused("The request could not be written."))?;
    if !known(request.url()) {
        return Err(Answer::refused("This address does not belong to a payment provider."));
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
        status @ (401 | 403 | 404) => return Err(Answer::refused(format!("The provider would not give the report. It answered {status}."))),
        status => return Err(Answer::Unknown { why: format!("The provider answered {status}.") }),
    }
    let mut out = Vec::new();
    while let Some(part) = reply.chunk().await.map_err(unheard)? {
        out.extend_from_slice(&part);
        if out.len() > REPORT {
            return Err(Answer::refused("The report is too large to read."));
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
    use serde_json::json;

    use super::*;

    #[test]
    fn a_notice_nobody_could_read_holds_only_the_payment_it_may_be_about() {
        use base64::Engine;
        let (payment, other) = (Uuid::from_u128(1), Uuid::from_u128(2).to_string());
        let may = |body: &str, provider_ref: Option<&str>| {
            let what = What::Notice { headers: HashMap::new(), body: base64::prelude::BASE64_STANDARD.encode(body) };
            let ask = Ask { id: Uuid::nil(), provider_account: Uuid::nil(), provider: String::new(), key_name: String::new(), settings: Value::Null, what };
            ask.says_of(payment, provider_ref)
        };
        let item = |reference: &str| json!({ "NotificationRequestItem": { "merchantReference": reference, "pspReference": "P1" } });
        let adyen = |references: &[&str]| json!({ "notificationItems": references.iter().map(|r| item(r)).collect::<Vec<_>>() }).to_string();
        let ours = payment.to_string();
        assert_eq!((may(&adyen(&[&ours]), None), may(&adyen(&[""]), None), may(&adyen(&[&other]), None)), (May::Names, May::Be, May::Not));
        assert_eq!((may(&adyen(&["old-system-9"]), Some("P2")), may(&adyen(&["", &ours]), None)), (May::Not, May::Names));
        assert_eq!((may(&adyen(&["", &other]), None), may(&adyen(&[&ours, &other]), None)), (May::Be, May::Names), "a part of it names nobody");
        let stripe = |kind: &str, object: Value| json!({ "type": kind, "data": { "object": object } }).to_string();
        let paid = |reference: &str| stripe("payment_intent.succeeded", json!({ "id": "pi_1", "metadata": { "harbor_payment": reference } }));
        assert_eq!((may(&paid(&ours), None), may(&paid(&other), None)), (May::Names, May::Not));
        assert_eq!(may(&stripe("payment_intent.succeeded", json!({ "id": "pi_1", "metadata": {} })), None), May::Not, "Harbor names every payment of its own");
        let dispute = stripe("charge.dispute.created", json!({ "id": "du_1", "payment_intent": "pi_1" }));
        assert_eq!((may(&dispute, None), may(&dispute, Some("pi_1")), may(&dispute, Some("pi_2"))), (May::Be, May::Names, May::Not));
        for made_up in ["", "{}", "[1]", "not a notice", r#"{"type":"recurring.token.updated","data":{"storedPaymentMethodId":"T1"}}"#] {
            assert_eq!(may(made_up, None), May::Not, "{made_up}");
        }
    }

    #[test]
    fn the_name_of_a_kept_notice_says_which_payment_it_names() {
        let (payment, id) = (Uuid::from_u128(1), Uuid::from_u128(9));
        let says = |between: &str| says_of_by_name(&format!("notices/unread/{id}/tidewater/0123456789abcdef-{between}{id}.json"), payment);
        assert_eq!(
            (says(&format!("{payment}-")), says(&format!("{id}-")), says("other-"), says("token-")),
            (Some(May::Names), Some(May::Not), Some(May::Not), Some(May::Not))
        );
        assert_eq!((says("open-"), says("")), (None, None), "and the release before gave it no such name");
    }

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
