//! A stand-in for Adyen, written from its public documentation and never held against the real
//! thing. It keeps a book of its own of what every card was charged. What the documentation
//! leaves open is said where it is decided.

use std::collections::{HashMap, VecDeque};

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Keys are kept for 7 to 14 days. The shortest is the hardest on whoever relies on them.
const KEYS_LAST: TimeDelta = TimeDelta::days(7);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Taken from the card or account.
    Taken,
    Refused,
    /// A bank debit that has not been settled.
    Pending,
    /// Authorised, and then the money never came.
    CaptureFailed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Charge {
    pub psp: String,
    pub merchant: String,
    pub reference: String,
    pub shopper: String,
    pub token: String,
    pub amount: i64,
    pub currency: String,
    pub method: String,
    pub state: State,
    /// Which of the merchant's keys asked for it, to tell two systems apart.
    pub asked_by: String,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Back {
    /// Accepted, and not given yet.
    Asked,
    Given,
    Refused,
    /// Given, and sent back by the bank.
    Returned,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Refund {
    pub psp: String,
    pub payment: String,
    pub reference: String,
    pub amount: i64,
    pub state: Back,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Dispute {
    pub psp: String,
    pub payment: String,
    pub amount: i64,
    /// The merchant does not have this money.
    pub withdrawn: bool,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Book {
    pub charges: Vec<Charge>,
    pub refunds: Vec<Refund>,
    pub disputes: Vec<Dispute>,
    /// Requests nobody who uses a key rightly would send.
    pub misuse: Vec<String>,
}

/// What happens to the next request about a stored method.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Next {
    Refuse(String),
    /// It is done as usual, and the answer gets lost.
    LoseAnswer,
    /// The request never arrives.
    LoseRequest,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stored {
    pub merchant: String,
    pub shopper: String,
    pub token: String,
    /// `visa`, or a bank debit such as `ach`.
    pub method: String,
    pub last_four: String,
}

/// Something that happens at the bank or the provider, and that no merchant asks for.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Store(Stored),
    Next {
        token: String,
        what: Vec<Next>,
    },
    /// Every key is refused until this is taken back.
    KeysRefused(bool),
    /// A pending bank debit arrives.
    Settle {
        payment: String,
    },
    Chargeback {
        payment: String,
        reason: String,
    },
    /// Nobody defended the dispute in time.
    DisputeLost {
        payment: String,
    },
    DisputeWon {
        payment: String,
    },
    SecondChargeback {
        payment: String,
    },
    CaptureFailed {
        payment: String,
    },
    RefundReturned {
        refund: String,
    },
    /// Whether notices about a dispute name the payment in `originalReference`, which a
    /// merchant has to switch on for some of them.
    NameOriginals(bool),
}

struct Answered {
    at: DateTime<Utc>,
    request: Value,
    status: u16,
    body: Value,
}

pub struct Bank {
    pub book: Book,
    stored: Vec<Stored>,
    next: HashMap<String, VecDeque<Next>>,
    keys: HashMap<String, Answered>,
    keys_refused: bool,
    name_originals: bool,
    /// Notices that were not taken yet, in the order they were made.
    pub outbox: Vec<Notice>,
    made: u64,
}

impl Default for Bank {
    fn default() -> Self {
        Self {
            book: Book::default(),
            stored: Vec::new(),
            next: HashMap::new(),
            keys: HashMap::new(),
            keys_refused: false,
            name_originals: true,
            outbox: Vec::new(),
            made: 0,
        }
    }
}

/// An item of a standard notice, before it is signed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notice {
    pub merchant: String,
    pub event: String,
    pub psp: String,
    pub original: String,
    pub reference: String,
    pub amount: i64,
    pub currency: String,
    pub success: bool,
    pub method: String,
    pub reason: String,
    pub shopper: String,
    pub at: DateTime<Utc>,
}

struct About<'a> {
    original: &'a str,
    reference: &'a str,
    amount: i64,
    success: bool,
    reason: &'a str,
}

/// An answer. None is one that never arrives.
pub type Said = Option<(u16, Value)>;

fn no(status: u16, code: &str, message: &str) -> (u16, Value) {
    (status, json!({ "status": status, "errorCode": code, "message": message, "errorType": "validation" }))
}

fn text(v: &Value, path: &str) -> String {
    v.pointer(path).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Bank debits, which can be taken back without a dispute.
fn debit(method: &str) -> bool {
    matches!(method, "ach" | "sepadirectdebit" | "directdebit_GB" | "eft_directdebit_CA")
}

impl Bank {
    fn number(&mut self) -> String {
        self.made += 1;
        format!("PSP{:013}", self.made)
    }

    pub fn refuses_keys(&self) -> Option<(u16, Value)> {
        self.keys_refused.then(|| no(401, "000", "HTTP Status Response - Unauthorized"))
    }

    /// The first answer to a key, for as long as the key is known.
    fn repeat(&mut self, key: &str, request: &Value, now: DateTime<Utc>) -> Option<(u16, Value)> {
        let known = self.keys.get(key).filter(|k| now - k.at < KEYS_LAST)?;
        // The documentation does not say what becomes of another request under a used key, so nobody may count on it.
        if known.request != *request {
            self.book.misuse.push(format!("the key {key} was used for another request"));
        }
        Some((known.status, known.body.clone()))
    }

    fn keep(&mut self, key: &str, request: &Value, now: DateTime<Utc>, (status, body): (u16, Value)) -> (u16, Value) {
        self.keys.insert(key.into(), Answered { at: now, request: request.clone(), status, body: body.clone() });
        (status, body)
    }

    /// Puts a notice about a payment in the outbox. It says success, unless told otherwise.
    fn tell(&mut self, c: &Charge, event: &str, psp: &str, about: About, now: DateTime<Utc>) {
        self.outbox.push(Notice {
            merchant: c.merchant.clone(),
            event: event.into(),
            psp: psp.into(),
            original: about.original.into(),
            reference: about.reference.into(),
            amount: about.amount,
            currency: c.currency.clone(),
            success: about.success,
            method: c.method.clone(),
            reason: about.reason.into(),
            shopper: c.shopper.clone(),
            at: now,
        });
    }

    /// `POST /payments` with a stored method.
    pub fn pay(&mut self, asked_by: &str, key: &str, request: &Value, now: DateTime<Utc>) -> Said {
        let token = text(request, "/paymentMethod/storedPaymentMethodId");
        let next = self.next.get_mut(&token).and_then(VecDeque::pop_front);
        if next == Some(Next::LoseRequest) {
            return None;
        }
        let said = self.paid(asked_by, key, request, now, &token, next.as_ref());
        (next != Some(Next::LoseAnswer)).then_some(said)
    }

    fn paid(&mut self, asked_by: &str, key: &str, request: &Value, now: DateTime<Utc>, token: &str, next: Option<&Next>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if key.len() > 64 {
            return no(422, "702", "The idempotency key is too long");
        }
        if key.is_empty() {
            self.book.misuse.push(format!("a charge of {token} was asked for without a key"));
        } else if let Some(said) = self.repeat(key, request, now) {
            return said;
        }
        let (merchant, shopper) = (text(request, "/merchantAccount"), text(request, "/shopperReference"));
        let (amount, currency) = (request.pointer("/amount/value").and_then(Value::as_i64).unwrap_or(0), text(request, "/amount/currency"));
        if amount <= 0 || currency.len() != 3 {
            return no(422, "100", "No amount specified");
        }
        let Some(method) = self.stored.iter().find(|s| s.merchant == merchant && s.shopper == shopper && s.token == token).map(|s| s.method.clone()) else {
            return no(422, "800", "Contract not found");
        };
        let (psp, reference) = (self.number(), text(request, "/reference"));
        let refusal = if let Some(Next::Refuse(code)) = next { Some(code.clone()) } else { None };
        // The page about bank debits could not be read. That they are answered with Received is a guess.
        let state = if refusal.is_some() {
            State::Refused
        } else if debit(&method) {
            State::Pending
        } else {
            State::Taken
        };
        let c = Charge {
            psp: psp.clone(),
            merchant,
            reference: reference.clone(),
            shopper,
            token: token.into(),
            amount,
            currency,
            method,
            state,
            asked_by: asked_by.into(),
            at: now,
        };
        self.book.charges.push(c.clone());
        let body = match (state, refusal) {
            (State::Refused, Some(code)) => {
                self.tell(&c, "AUTHORISATION", &psp, About { original: "", reference: &reference, amount, success: false, reason: "Refused" }, now);
                json!({ "pspReference": psp, "resultCode": "Refused", "refusalReason": "Refused", "refusalReasonCode": code, "merchantReference": reference })
            }
            (State::Pending, _) => json!({ "pspReference": psp, "resultCode": "Received", "merchantReference": reference }),
            _ => {
                self.tell(&c, "AUTHORISATION", &psp, About { original: "", reference: &reference, amount, success: true, reason: "" }, now);
                json!({ "pspReference": psp, "resultCode": "Authorised", "merchantReference": reference, "amount": request["amount"] })
            }
        };
        if key.is_empty() { (200, body) } else { self.keep(key, request, now, (200, body)) }
    }

    /// `POST /payments/{psp}/refunds`. Whether it can be given is said in a notice.
    pub fn refund(&mut self, payment: &str, key: &str, request: &Value, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if let Some(said) = self.repeat(key, request, now) {
            return said;
        }
        let Some(c) = self.book.charges.iter().find(|c| c.psp == payment).cloned() else {
            return no(422, "167", "Original pspReference required for this operation");
        };
        let amount = request.pointer("/amount/value").and_then(Value::as_i64).unwrap_or(0);
        let (psp, reference) = (self.number(), text(request, "/reference"));
        let before: i64 = self.book.refunds.iter().filter(|r| r.payment == payment && matches!(r.state, Back::Asked | Back::Given)).map(|r| r.amount).sum();
        let why = if c.state != State::Taken {
            "Transaction hasn't been captured, refund not possible"
        } else if amount <= 0 || before + amount > c.amount {
            "Requested refund amount too high"
        } else {
            ""
        };
        let state = if why.is_empty() { Back::Given } else { Back::Refused };
        self.book.refunds.push(Refund { psp: psp.clone(), payment: payment.into(), reference: reference.clone(), amount, state, at: now });
        self.tell(&c, "REFUND", &psp, About { original: payment, reference: &reference, amount, success: why.is_empty(), reason: why }, now);
        let body = json!({ "merchantAccount": c.merchant, "paymentPspReference": payment, "pspReference": psp, "reference": reference, "status": "received", "amount": request["amount"] });
        self.keep(key, request, now, (201, body))
    }

    /// `POST /cancels`, for a payment known only by the merchant's reference.
    pub fn cancel(&mut self, key: &str, request: &Value, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if let Some(said) = self.repeat(key, request, now) {
            return said;
        }
        let (psp, about) = (self.number(), text(request, "/paymentReference"));
        if let Some(n) = self.book.charges.iter().position(|c| c.reference == about && c.state == State::Taken) {
            self.book.charges[n].state = State::Cancelled;
            let c = self.book.charges[n].clone();
            self.tell(&c, "TECHNICAL_CANCEL", &psp, About { original: &c.psp, reference: &c.reference, amount: c.amount, success: true, reason: "" }, now);
        }
        let body = json!({ "paymentReference": about, "pspReference": psp, "reference": request["reference"], "status": "received" });
        self.keep(key, request, now, (201, body))
    }

    /// `GET /storedPaymentMethods`.
    pub fn list(&self, merchant: &str, shopper: &str) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        let methods: Vec<Value> = self
            .stored
            .iter()
            .filter(|s| s.merchant == merchant && s.shopper == shopper)
            .map(|s| {
                let models = json!(["CardOnFile", "Subscription", "UnscheduledCardOnFile"]);
                if debit(&s.method) {
                    json!({ "id": s.token, "type": s.method, "name": "Bank account", "lastFour": s.last_four, "supportedRecurringProcessingModels": models })
                } else {
                    json!({ "id": s.token, "type": "scheme", "brand": s.method, "name": "VISA", "lastFour": s.last_four, "expiryMonth": "12", "expiryYear": "2099", "supportedRecurringProcessingModels": models })
                }
            })
            .collect();
        (200, json!({ "merchantAccount": merchant, "shopperReference": shopper, "storedPaymentMethods": methods }))
    }

    fn charge_at(&self, payment: &str) -> Result<usize, String> {
        self.book.charges.iter().position(|c| c.psp == payment).ok_or_else(|| format!("there is no payment {payment}"))
    }

    fn dispute_at(&self, payment: &str) -> Result<usize, String> {
        self.book.disputes.iter().position(|d| d.payment == payment).ok_or_else(|| format!("{payment} is not disputed"))
    }

    /// A step of a dispute. All of its notices carry the reference of the dispute.
    fn dispute(&mut self, payment: &str, event: &str, withdrawn: bool, reason: &str, now: DateTime<Utc>) -> Result<(), String> {
        let (c, d) = (self.book.charges[self.charge_at(payment)?].clone(), self.dispute_at(payment)?);
        self.book.disputes[d].withdrawn = withdrawn;
        let d = self.book.disputes[d].clone();
        let original = if self.name_originals || event == "CHARGEBACK" { payment } else { "" };
        self.tell(&c, event, &d.psp, About { original, reference: &c.reference, amount: d.amount, success: true, reason }, now);
        Ok(())
    }

    pub fn happen(&mut self, event: Event, now: DateTime<Utc>) -> Result<(), String> {
        match event {
            Event::Store(s) => self.stored.push(s),
            Event::Next { token, what } => self.next.entry(token).or_default().extend(what),
            Event::KeysRefused(refused) => self.keys_refused = refused,
            Event::NameOriginals(named) => self.name_originals = named,
            Event::Settle { payment } => {
                let n = self.charge_at(&payment)?;
                if self.book.charges[n].state != State::Pending {
                    return Err(format!("{payment} is not pending"));
                }
                self.book.charges[n].state = State::Taken;
                let c = self.book.charges[n].clone();
                self.tell(&c, "AUTHORISATION", &c.psp, About { original: "", reference: &c.reference, amount: c.amount, success: true, reason: "" }, now);
            }
            Event::Chargeback { payment, reason } => {
                let n = self.charge_at(&payment)?;
                if self.book.charges[n].state != State::Taken {
                    return Err(format!("{payment} was not taken"));
                }
                let (psp, amount) = (self.number(), self.book.charges[n].amount);
                self.book.disputes.push(Dispute { psp, payment: payment.clone(), amount, withdrawn: true, at: now });
                self.dispute(&payment, "CHARGEBACK", true, &reason, now)?;
            }
            Event::DisputeLost { payment } => self.dispute(&payment, "DISPUTE_DEFENSE_PERIOD_ENDED", true, "", now)?,
            Event::DisputeWon { payment } => self.dispute(&payment, "CHARGEBACK_REVERSED", false, "", now)?,
            Event::SecondChargeback { payment } => self.dispute(&payment, "SECOND_CHARGEBACK", true, "", now)?,
            Event::CaptureFailed { payment } => {
                let n = self.charge_at(&payment)?;
                self.book.charges[n].state = State::CaptureFailed;
                let (c, psp) = (self.book.charges[n].clone(), self.number());
                self.tell(
                    &c,
                    "CAPTURE_FAILED",
                    &psp,
                    About { original: &payment, reference: &c.reference, amount: c.amount, success: true, reason: "Capture failed" },
                    now,
                );
            }
            Event::RefundReturned { refund } => {
                let n = self.book.refunds.iter().position(|r| r.psp == refund && r.state == Back::Given).ok_or("this refund was not given")?;
                self.book.refunds[n].state = Back::Returned;
                let r = self.book.refunds[n].clone();
                let c = self.book.charges[self.charge_at(&r.payment)?].clone();
                self.tell(
                    &c,
                    "REFUND_FAILED",
                    &r.psp,
                    About { original: &r.payment, reference: &r.reference, amount: r.amount, success: true, reason: "The account is closed" },
                    now,
                );
            }
        }
        Ok(())
    }
}

/// Signs an item over its eight fields, as the documentation describes.
pub fn sign(n: &Notice, key: &[u8]) -> String {
    use base64::Engine;
    use hmac::{KeyInit, Mac};
    let over =
        [&n.psp, &n.original, &n.merchant, &n.reference, &n.amount.to_string(), &n.currency, &n.event, &n.success.to_string()].map(String::as_str).join(":");
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(key).unwrap_or_else(|_| unreachable!("a key can have any length"));
    mac.update(over.as_bytes());
    base64::prelude::BASE64_STANDARD.encode(mac.finalize().into_bytes())
}

/// The body of one delivery.
pub fn letter(n: &Notice, key: &[u8]) -> Value {
    json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": {
        "additionalData": { "hmacSignature": sign(n, key), "shopperReference": n.shopper, "shopperInteraction": "ContAuth" },
        "pspReference": n.psp, "originalReference": n.original, "merchantAccountCode": n.merchant, "merchantReference": n.reference,
        "amount": { "value": n.amount, "currency": n.currency }, "eventCode": n.event, "success": n.success.to_string(),
        "eventDate": n.at.to_rfc3339(), "paymentMethod": n.method, "reason": n.reason,
    } }] })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank() -> Bank {
        let mut b = Bank::default();
        for (token, method) in [("CARD", "visa"), ("DEBIT", "ach")] {
            let s = Stored { merchant: "Shop".into(), shopper: "S1".into(), token: token.into(), method: method.into(), last_four: "1111".into() };
            b.happen(Event::Store(s), Utc::now()).unwrap();
        }
        b
    }

    fn ask(token: &str, reference: &str) -> Value {
        json!({ "merchantAccount": "Shop", "amount": { "value": 12_900, "currency": "USD" }, "reference": reference, "shopperReference": "S1", "paymentMethod": { "storedPaymentMethodId": token } })
    }

    #[test]
    fn it_signs_like_the_example_in_the_documentation() {
        let n = Notice {
            merchant: "TestMerchant".into(),
            event: "AUTHORISATION".into(),
            psp: "7914073381342284".into(),
            original: String::new(),
            reference: "TestPayment-1407325143704".into(),
            amount: 1130,
            currency: "EUR".into(),
            success: true,
            method: String::new(),
            reason: String::new(),
            shopper: String::new(),
            at: Utc::now(),
        };
        let key = hex::decode("44782DEF547AAA06C910C43932B1EB0C71FC68D9D0C057550C48EC2ACF6BA056").unwrap();
        assert_eq!(sign(&n, &key), "coqCmt/IZ4E3CzPvMY8zTjQVL5hYJUiBRg8UU+iCWo0=");
    }

    #[test]
    fn a_key_takes_the_money_once_until_it_is_forgotten() {
        let (mut b, now) = (bank(), Utc::now());
        let first = b.pay("k", "one", &ask("CARD", "R1"), now);
        assert_eq!(first, b.pay("k", "one", &ask("CARD", "R1"), now + TimeDelta::days(6)));
        assert_eq!((b.book.charges.len(), b.book.misuse.len()), (1, 0));
        b.pay("k", "one", &ask("CARD", "R1"), now + TimeDelta::days(7));
        assert_eq!(b.book.charges.len(), 2, "after a week the same request takes the money again");
        b.pay("k", "one", &ask("CARD", "R2"), now + TimeDelta::days(8));
        assert_eq!(b.book.misuse.len(), 1);
    }

    #[test]
    fn a_lost_answer_took_the_money_and_a_lost_request_did_not() {
        let (mut b, now) = (bank(), Utc::now());
        b.happen(Event::Next { token: "CARD".into(), what: vec![Next::LoseRequest, Next::LoseAnswer] }, now).unwrap();
        assert_eq!((b.pay("k", "a", &ask("CARD", "R1"), now), b.book.charges.len()), (None, 0));
        assert_eq!((b.pay("k", "a", &ask("CARD", "R1"), now), b.book.charges.len()), (None, 1));
        assert!(b.pay("k", "a", &ask("CARD", "R1"), now).is_some_and(|s| s.1["resultCode"] == "Authorised"));
        assert_eq!(b.book.charges.len(), 1);
    }

    #[test]
    fn no_more_is_given_back_than_was_taken() {
        let (mut b, now) = (bank(), Utc::now());
        b.pay("k", "a", &ask("CARD", "R1"), now);
        let psp = b.book.charges[0].psp.clone();
        for key in ["f1", "f2"] {
            assert_eq!(b.refund(&psp, key, &json!({ "amount": { "value": 10_000, "currency": "USD" }, "reference": key }), now).0, 201);
        }
        assert_eq!(b.book.refunds.iter().map(|r| r.state).collect::<Vec<_>>(), [Back::Given, Back::Refused]);
        assert_eq!(b.outbox.iter().filter(|n| n.event == "REFUND").map(|n| n.success).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn a_bank_debit_arrives_later_and_can_come_back() {
        let (mut b, now) = (bank(), Utc::now());
        b.pay("k", "a", &ask("DEBIT", "R1"), now);
        let psp = b.book.charges[0].psp.clone();
        let back = || Event::Chargeback { payment: psp.clone(), reason: "R10".into() };
        assert!(b.happen(back(), now).is_err(), "nothing has been taken yet");
        b.happen(Event::Settle { payment: psp.clone() }, now).unwrap();
        b.happen(back(), now + TimeDelta::days(50)).unwrap();
        assert!(b.book.disputes[0].withdrawn);
        assert_eq!(b.outbox.iter().map(|n| n.event.as_str()).collect::<Vec<_>>(), ["AUTHORISATION", "CHARGEBACK"]);
    }
}
