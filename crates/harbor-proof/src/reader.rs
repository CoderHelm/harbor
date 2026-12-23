//! The card readers of the stand-in provider, as its pages about in-person payments describe them.

use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::bank::{About, Bank, Charge, Said, State, text};

/// What the book has in place of a stored card.
pub const READER: &str = "at a reader";
/// A reader knows a request by its number for this long.
const NUMBERS_LAST: TimeDelta = TimeDelta::hours(48);

/// What somebody does at the reader when the next payment is asked for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtReader {
    /// A member holds a card to it.
    Pays { shopper: String },
    /// The bank says no to the card.
    Refused,
    /// The member presses the red button.
    Stops,
    /// The member still looks for the card. The connection gives up before that.
    Waits,
    /// The card is taken, and the answer gets lost.
    PaysUnheard { shopper: String },
    /// The card is taken, and then the reader is off the network until it is said to be back.
    PaysAndIsGone { shopper: String },
    /// The request never reaches the reader.
    Unreached,
    /// The request is under way for so long that the connection gives up before it arrives.
    Slow,
}

struct Asked {
    at: DateTime<Utc>,
    merchant: String,
    asked_by: String,
    reference: String,
    amount: i64,
    currency: String,
    /// Empty while the member is still at it.
    said: Option<Value>,
}

#[derive(Default)]
pub struct Readers {
    next: HashMap<String, VecDeque<AtReader>>,
    /// By the reader, and by the number and sender of the request.
    asked: HashMap<(String, String), Asked>,
    under_way: Vec<((String, String), Asked)>,
    silent: HashSet<String>,
    held: HashMap<String, Held>,
}

/// Questions a reader answers only when enough of them are there.
struct Held {
    until: u32,
    came: u32,
}

fn minor(v: Option<&Value>) -> Option<i64> {
    let (whole, part) = match v?.as_number()?.to_string() {
        n if n.contains('.') => n.split_once('.').map(|(w, p)| (w.to_string(), format!("{p:0<2}")))?,
        n => (n, "00".into()),
    };
    if part.len() > 2 {
        return None;
    }
    format!("{whole}{part}").parse().ok()
}

fn major(minor: i64) -> Value {
    if minor % 100 == 0 { json!(minor / 100) } else { format!("{}.{:02}", minor / 100, minor % 100).parse().map_or(Value::Null, Value::Number) }
}

/// The part of an answer that says how the payment itself went.
fn ended(a: &Asked, at: DateTime<Utc>, went: Result<&str, (&str, &str)>) -> Value {
    let tender = format!("BV0q{:015}", at.timestamp_millis());
    let sale = json!({ "SaleTransactionID": { "TransactionID": a.reference, "TimeStamp": a.at } });
    match went {
        Ok(psp) => json!({
            "POIData": { "POIReconciliationID": "1000", "POITransactionID": { "TimeStamp": at, "TransactionID": format!("{tender}.{psp}") } },
            "PaymentResult": { "AmountsResp": { "AuthorizedAmount": major(a.amount), "Currency": a.currency } },
            "Response": { "AdditionalResponse": format!("merchantReference={}&posAuthAmountValue={}&pspReference={psp}", a.reference, a.amount), "Result": "Success" },
            "SaleData": sale,
        }),
        Err((condition, why)) => json!({
            "POIData": { "POIReconciliationID": "1000", "POITransactionID": { "TimeStamp": at, "TransactionID": tender } },
            "Response": { "AdditionalResponse": format!("refusalReason={}", why.replace(' ', "%20")), "ErrorCondition": condition, "Result": "Failure" },
            "SaleData": sale,
        }),
    }
}

impl Bank {
    pub(crate) fn at_reader(&mut self, device: String, what: Vec<AtReader>) {
        self.readers.next.entry(device).or_default().extend(what);
    }

    /// A reader stops waiting by itself, and says so to whoever asks.
    pub(crate) fn nobody_at_reader(&mut self, device: &str, now: DateTime<Utc>) {
        self.readers.next.remove(device);
        for (_, asked) in self.readers.asked.iter_mut().filter(|((d, _), a)| d == device && a.said.is_none()) {
            asked.said = Some(ended(asked, now, Err(("Cancel", "108 Shopper cancelled tx"))));
        }
    }

    pub(crate) fn reader_forgets(&mut self, device: &str) {
        self.readers.asked.retain(|(d, _), _| d != device);
    }

    pub(crate) fn reader_silent(&mut self, device: String, silent: bool) {
        if silent {
            self.readers.silent.insert(device);
        } else {
            self.readers.silent.remove(&device);
        }
    }

    pub(crate) fn reader_holds_answers(&mut self, device: String, until: u32) {
        self.readers.held.insert(device, Held { until, came: 0 });
    }

    /// Counts what a reader is sent, if it is a question about a payment.
    pub fn question_comes(&mut self, device: &str, message: &Value) {
        if text(message, "/SaleToPOIRequest/MessageHeader/MessageCategory") == "TransactionStatus"
            && let Some(held) = self.readers.held.get_mut(device)
        {
            held.came += 1;
        }
    }

    /// How many asked since the reader began to hold its answers.
    pub fn questions(&self, device: &str) -> u32 {
        self.readers.held.get(device).map_or(0, |h| h.came)
    }

    pub fn holds_answers(&self, device: &str, message: &Value) -> bool {
        text(message, "/SaleToPOIRequest/MessageHeader/MessageCategory") == "TransactionStatus"
            && self.readers.held.get(device).is_some_and(|h| h.came < h.until)
    }

    /// The requests that were slow are at the reader now, which waits for a card.
    pub(crate) fn arrives_at_reader(&mut self, device: &str) -> Result<(), String> {
        let (here, elsewhere): (Vec<_>, Vec<_>) = std::mem::take(&mut self.readers.under_way).into_iter().partition(|((d, _), _)| d == device);
        self.readers.under_way = elsewhere;
        if here.is_empty() {
            return Err(format!("nothing is under way to {device}"));
        }
        self.readers.asked.extend(here);
        Ok(())
    }

    /// The member who took so long holds the card to the reader at last.
    pub(crate) fn finish_at_reader(&mut self, device: &str, shopper: &str, now: DateTime<Utc>) -> Result<(), String> {
        let waits = self.readers.asked.iter().find(|((d, _), a)| d == device && a.said.is_none()).map(|(k, _)| k.clone());
        let key = waits.ok_or_else(|| format!("nobody waits at {device}"))?;
        let mut asked = self.readers.asked.remove(&key).ok_or("it is gone")?;
        let psp = self.taken_at_reader(&asked, shopper, now);
        asked.said = Some(ended(&asked, now, Ok(&psp)));
        self.readers.asked.insert(key, asked);
        Ok(())
    }

    fn taken_at_reader(&mut self, a: &Asked, shopper: &str, now: DateTime<Utc>) -> String {
        let psp = self.number();
        let c = Charge {
            psp: psp.clone(),
            merchant: a.merchant.clone(),
            reference: a.reference.clone(),
            shopper: shopper.into(),
            token: READER.into(),
            amount: a.amount,
            currency: a.currency.clone(),
            method: "visa".into(),
            state: State::Taken,
            asked_by: a.asked_by.clone(),
            at: now,
        };
        self.book.charges.push(c.clone());
        self.moved(&c, "", "Settled", a.amount, now);
        self.tell(&c, "AUTHORISATION", &psp, About { original: "", reference: &a.reference, amount: a.amount, success: true, reason: "" }, now);
        psp
    }

    /// `POST /v1/merchants/{merchant}/devices/{device}/sync`.
    pub fn sync(&mut self, asked_by: &str, merchant: &str, device: &str, message: &Value, now: DateTime<Utc>) -> Said {
        if let Some(refused) = self.refuses_keys() {
            return Some(refused);
        }
        let request = &message["SaleToPOIRequest"];
        let (sale, service, category) =
            (text(request, "/MessageHeader/SaleID"), text(request, "/MessageHeader/ServiceID"), text(request, "/MessageHeader/MessageCategory"));
        if service.is_empty() || service.len() > 10 || !service.bytes().all(|b| b.is_ascii_alphanumeric()) || text(request, "/MessageHeader/POIID") != device {
            self.book.misuse.push(format!("a message to {device} has the number {service:?} and is addressed to {}", text(request, "/MessageHeader/POIID")));
            return Some((400, json!({ "errorCode": "invalid header" })));
        }
        if self.readers.silent.contains(device) {
            return None;
        }
        let mut header = request["MessageHeader"].clone();
        header["MessageType"] = json!("Response");
        let answer = |name: &str, body: Value| Some((200, json!({ "SaleToPOIResponse": { "MessageHeader": header, name: body } })));
        match category.as_str() {
            "Payment" => {
                let next = self.readers.next.get_mut(device).and_then(VecDeque::pop_front).unwrap_or(AtReader::Unreached);
                if next == AtReader::Unreached {
                    return None;
                }
                let key = (device.to_string(), format!("{sale}/{service}"));
                if self.readers.asked.get(&key).is_some_and(|a| now - a.at < NUMBERS_LAST) {
                    self.book.misuse.push(format!("two payments at {device} have the number {service}"));
                }
                let body = &request["PaymentRequest"];
                let Some(amount) = minor(body.pointer("/PaymentTransaction/AmountsReq/RequestedAmount")).filter(|a| *a > 0) else {
                    self.book.misuse.push(format!("a payment at {device} has no amount that can be read: {body}"));
                    return Some((400, json!({ "errorCode": "invalid amount" })));
                };
                let mut asked = Asked {
                    at: now,
                    merchant: merchant.into(),
                    asked_by: asked_by.into(),
                    reference: text(body, "/SaleData/SaleTransactionID/TransactionID"),
                    amount,
                    currency: text(body, "/PaymentTransaction/AmountsReq/Currency"),
                    said: None,
                };
                if next == AtReader::Slow {
                    self.readers.under_way.push((key, asked));
                    return None;
                }
                let said = match &next {
                    AtReader::Pays { shopper } | AtReader::PaysUnheard { shopper } | AtReader::PaysAndIsGone { shopper } => {
                        let psp = self.taken_at_reader(&asked, shopper, now);
                        Some(ended(&asked, now, Ok(&psp)))
                    }
                    AtReader::Refused => Some(ended(&asked, now, Err(("Refusal", "Refused")))),
                    AtReader::Stops => Some(ended(&asked, now, Err(("Cancel", "108 Shopper cancelled tx")))),
                    AtReader::Waits | AtReader::Unreached | AtReader::Slow => None,
                };
                asked.said.clone_from(&said);
                self.readers.asked.insert(key, asked);
                if matches!(next, AtReader::PaysAndIsGone { .. }) {
                    self.readers.silent.insert(device.into());
                    return None;
                }
                if matches!(next, AtReader::PaysUnheard { .. }) {
                    return None;
                }
                answer("PaymentResponse", said?)
            }
            "TransactionStatus" => {
                let about = &request["TransactionStatusRequest"]["MessageReference"];
                let key = (device.to_string(), format!("{}/{}", text(about, "/SaleID"), text(about, "/ServiceID")));
                let status = match self.readers.asked.get(&key).filter(|a| now - a.at < NUMBERS_LAST) {
                    None => {
                        json!({ "Response": { "ErrorCondition": "NotFound", "Result": "Failure", "AdditionalResponse": "message=Message%20not%20found." } })
                    }
                    Some(Asked { said: None, .. }) => {
                        json!({ "MessageReference": about, "Response": { "ErrorCondition": "InProgress", "Result": "Failure", "AdditionalResponse": "detailedStatus=TENDER_CREATED" } })
                    }
                    Some(Asked { said: Some(said), .. }) => json!({
                        "MessageReference": about,
                        "RepeatedMessageResponse": { "RepeatedResponseMessageBody": { "PaymentResponse": said } },
                        "Response": { "Result": "Success" },
                    }),
                };
                answer("TransactionStatusResponse", status)
            }
            other => {
                self.book.misuse.push(format!("a reader was sent {other}"));
                Some((400, json!({ "errorCode": "unknown message" })))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bank::Event;

    fn message(category: &str, service: &str, name: &str, body: Value) -> Value {
        json!({ "SaleToPOIRequest": {
            "MessageHeader": { "SaleID": "Desk", "ServiceID": service, "POIID": "R1", "MessageCategory": category },
            name: body,
        }})
    }

    #[test]
    fn answers_are_held_until_enough_have_asked() {
        let mut b = Bank::default();
        let question = message("TransactionStatus", "S1", "TransactionStatusRequest", json!({}));
        let payment = message("Payment", "P1", "PaymentRequest", json!({}));
        assert!(!b.holds_answers("R1", &question));
        b.reader_holds_answers("R1".into(), 2);
        for came in 0..2 {
            assert_eq!(b.questions("R1"), came);
            assert!(b.holds_answers("R1", &question) && !b.holds_answers("R1", &payment) && !b.holds_answers("R2", &question));
            b.question_comes("R1", &payment);
            b.question_comes("R1", &question);
        }
        assert!(!b.holds_answers("R1", &question));
    }

    fn pay(b: &mut Bank, service: &str, amount: Value) -> Said {
        let body = json!({
            "SaleData": { "SaleTransactionID": { "TransactionID": "ref" } },
            "PaymentTransaction": { "AmountsReq": { "Currency": "USD", "RequestedAmount": amount } },
        });
        b.sync("k", "Shop", "R1", &message("Payment", service, "PaymentRequest", body), Utc::now())
    }

    fn status(b: &mut Bank, service: &str) -> Value {
        let body = json!({ "MessageReference": { "SaleID": "Desk", "ServiceID": service, "MessageCategory": "Payment" } });
        let said = b.sync("k", "Shop", "R1", &message("TransactionStatus", "S1", "TransactionStatusRequest", body), Utc::now());
        said.map(|s| s.1["SaleToPOIResponse"]["TransactionStatusResponse"].clone()).unwrap_or_default()
    }

    #[test]
    fn a_reader_says_later_what_became_of_a_payment() {
        let mut b = Bank::default();
        assert_eq!(pay(&mut b, "P0", json!(129.5)), None, "nobody is at the reader");
        assert_eq!(status(&mut b, "P0")["Response"]["ErrorCondition"], "NotFound");
        b.at_reader("R1".into(), vec![AtReader::Waits, AtReader::PaysUnheard { shopper: "S1".into() }, AtReader::Refused]);
        assert_eq!(pay(&mut b, "P1", json!(129.5)), None);
        assert_eq!(status(&mut b, "P1")["Response"]["ErrorCondition"], "InProgress");
        assert!(b.book.charges.is_empty());
        b.finish_at_reader("R1", "S1", Utc::now()).unwrap();
        let repeated = status(&mut b, "P1");
        assert_eq!(
            repeated["RepeatedMessageResponse"]["RepeatedResponseMessageBody"]["PaymentResponse"]["PaymentResult"]["AmountsResp"]["AuthorizedAmount"],
            129.5
        );
        assert_eq!(pay(&mut b, "P2", json!(12)), None);
        let amounts: Vec<i64> = b.book.charges.iter().map(|c| c.amount).collect();
        assert_eq!(amounts, vec![12_950, 1_200]);
        assert_eq!(pay(&mut b, "P3", json!(12)).unwrap().1["SaleToPOIResponse"]["PaymentResponse"]["Response"]["Result"], "Failure");
        assert!(b.book.misuse.is_empty(), "{:?}", b.book.misuse);
        assert!(b.finish_at_reader("R1", "S1", Utc::now()).is_err(), "nobody waits any more");
    }

    #[test]
    fn a_reader_somebody_left_takes_nothing_more() {
        let mut b = Bank::default();
        b.at_reader("R1".into(), vec![AtReader::Waits]);
        assert_eq!(pay(&mut b, "P1", json!(12)), None);
        b.nobody_at_reader("R1", Utc::now());
        let said = status(&mut b, "P1");
        assert_eq!(said["RepeatedMessageResponse"]["RepeatedResponseMessageBody"]["PaymentResponse"]["Response"]["ErrorCondition"], "Cancel");
        assert!(b.finish_at_reader("R1", "S1", Utc::now()).is_err());
        assert!(b.book.charges.is_empty());
        b.reader_forgets("R1");
        assert_eq!(status(&mut b, "P1")["Response"]["ErrorCondition"], "NotFound");
    }

    #[test]
    fn a_silent_reader_says_nothing_and_forgets_nothing() {
        let mut b = Bank::default();
        b.at_reader("R1".into(), vec![AtReader::Waits]);
        pay(&mut b, "P1", json!(12));
        b.reader_silent("R1".into(), true);
        assert_eq!(status(&mut b, "P1"), Value::Null);
        b.reader_silent("R1".into(), false);
        assert_eq!(status(&mut b, "P1")["Response"]["ErrorCondition"], "InProgress");
    }

    #[test]
    fn a_reader_that_took_the_money_and_is_gone_says_so_once_it_is_back() {
        let mut b = Bank::default();
        b.at_reader("R1".into(), vec![AtReader::PaysAndIsGone { shopper: "S1".into() }]);
        assert_eq!(pay(&mut b, "P1", json!(12)), None);
        assert_eq!((status(&mut b, "P1"), b.book.charges.len()), (Value::Null, 1));
        b.reader_silent("R1".into(), false);
        assert_eq!(status(&mut b, "P1")["RepeatedMessageResponse"]["RepeatedResponseMessageBody"]["PaymentResponse"]["Response"]["Result"], "Success");
    }

    #[test]
    fn a_slow_request_is_not_known_before_it_arrives() {
        let mut b = Bank::default();
        b.at_reader("R1".into(), vec![AtReader::Slow]);
        assert!(b.arrives_at_reader("R1").is_err(), "nothing was sent yet");
        assert_eq!(pay(&mut b, "P1", json!(12)), None);
        assert_eq!(status(&mut b, "P1")["Response"]["ErrorCondition"], "NotFound");
        assert!(b.finish_at_reader("R1", "S1", Utc::now()).is_err(), "the reader does not wait for a card yet");
        b.arrives_at_reader("R1").unwrap();
        assert_eq!(status(&mut b, "P1")["Response"]["ErrorCondition"], "InProgress");
        b.finish_at_reader("R1", "S1", Utc::now()).unwrap();
        assert_eq!(b.book.charges.len(), 1);
    }

    #[test]
    fn a_payment_taken_again_has_another_number() {
        let mut b = Bank::default();
        b.at_reader("R1".into(), vec![AtReader::Pays { shopper: "S1".into() }]);
        pay(&mut b, "P1", json!(12)).unwrap();
        let first = b.book.charges[0].clone();
        b.happen(Event::TakenAgain { payment: first.psp.clone() }, Utc::now()).unwrap();
        let second = &b.book.charges[1];
        assert_eq!((&second.reference, second.amount, second.state), (&first.reference, first.amount, State::Taken));
        assert_ne!(second.psp, first.psp);
        assert_eq!(b.outbox.iter().filter(|n| n.reference == "ref" && n.success).count(), 2);
    }

    #[test]
    fn a_number_used_twice_is_written_down() {
        let mut b = Bank::default();
        b.at_reader("R1".into(), vec![AtReader::Stops, AtReader::Stops]);
        pay(&mut b, "P1", json!(12));
        pay(&mut b, "P1", json!(12));
        assert_eq!(b.book.misuse.len(), 1);
        assert_eq!(minor(Some(&json!(0.1))), Some(10));
        assert_eq!(minor(Some(&json!(1.234))), None);
    }
}
