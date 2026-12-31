//! The stand-in provider's page on which a payer pays by themselves. What the documentation leaves
//! open is a habit here, and the stories run with it both ways.

use std::collections::VecDeque;

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::bank::{About, Bank, Charge, Next, Said, State, no, text};

/// What stands in the place of a stored method for whatever is paid on a page. What happens to the
/// next request for a page is asked for under this name as well.
pub const PAGE: &str = "PAGE";
/// The same for a request to close one.
pub const CLOSE: &str = "CLOSE";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnPage {
    /// The bank says no, and the page asks for another card.
    Refused,
    Pays,
    /// The payer still has to confirm it with their bank. That can take minutes.
    Begins,
    /// They do. The page may be closed by then, but the payment was begun before.
    Confirms,
    PaysByDebit,
}

/// What the documentation does not say.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Habits {
    /// A page says `paymentPending` as soon as a payment is begun on it, and not still `active`.
    pub shows_begun: bool,
    /// A closed page goes on to say `paymentPending` while a payment begun before has no end, and not `expired`.
    pub remembers_begun: bool,
}

impl Default for Habits {
    fn default() -> Self {
        Self { shows_begun: true, remembers_begun: true }
    }
}

pub(crate) struct PayPage {
    id: String,
    request: Value,
    asked_by: String,
    ends: DateTime<Utc>,
    closed: bool,
    begun: u32,
    done: bool,
}

#[derive(Default)]
pub(crate) struct Pages {
    all: Vec<PayPage>,
    pub(crate) habits: Habits,
}

impl PayPage {
    fn status(&self, habits: Habits, now: DateTime<Utc>) -> &'static str {
        let over = self.closed || now >= self.ends;
        match (self.done, self.begun > 0, over) {
            (true, _, _) => "completed",
            (_, true, false) if habits.shows_begun => "paymentPending",
            (_, true, true) if habits.remembers_begun => "paymentPending",
            (_, _, true) => "expired",
            _ => "active",
        }
    }

    fn body(&self, habits: Habits, now: DateTime<Utc>) -> Value {
        let r = &self.request;
        json!({
            "id": self.id, "url": format!("https://pages.invalid/{}", self.id), "status": self.status(habits, now), "expiresAt": self.ends.to_rfc3339(),
            "amount": r["amount"], "merchantAccount": r["merchantAccount"], "reference": r["reference"], "countryCode": r["countryCode"], "reusable": false,
        })
    }
}

impl Bank {
    /// The page a payment was made on, for its notice.
    pub(crate) fn page_of(&self, c: &Charge) -> Option<String> {
        if c.token != PAGE {
            return None;
        }
        self.pay_pages.all.iter().find(|p| text(&p.request, "/reference") == c.reference).map(|p| p.id.clone())
    }

    fn next_for(&mut self, name: &str) -> Option<Next> {
        self.next.get_mut(name).and_then(VecDeque::pop_front)
    }

    /// `POST /paymentLinks`.
    pub fn make_page(&mut self, asked_by: &str, key: &str, request: &Value, now: DateTime<Utc>) -> Said {
        let next = self.next_for(PAGE);
        if next == Some(Next::LoseRequest) {
            return None;
        }
        let said = self.page_made(asked_by, key, request, now);
        (next != Some(Next::LoseAnswer)).then_some(said)
    }

    fn page_made(&mut self, asked_by: &str, key: &str, request: &Value, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if key.is_empty() {
            self.book.misuse.push("a page to pay on was asked for without a key".into());
        } else if let Some(said) = self.repeat(key, request, now) {
            return said;
        }
        let amount = request.pointer("/amount/value").and_then(Value::as_i64).unwrap_or(0);
        if amount <= 0 || text(request, "/reference").is_empty() || text(request, "/merchantAccount").is_empty() {
            return no(422, "100", "Required field is missing");
        }
        if request["reusable"] == true {
            self.book.misuse.push("a page for one bill was made for any number of payments".into());
        }
        // A link lasts for a day unless it is told otherwise, and never for more than 70.
        let ends = match request["expiresAt"].as_str().map(DateTime::parse_from_rfc3339) {
            None => now + TimeDelta::hours(24),
            Some(Ok(at)) if at > now && at <= now + TimeDelta::days(70) => at.into(),
            Some(_) => return no(422, "1002", "Invalid expiresAt"),
        };
        let page =
            PayPage { id: format!("PL{}", self.number()), request: request.clone(), asked_by: asked_by.into(), ends, closed: false, begun: 0, done: false };
        let mut body = page.body(self.pay_pages.habits, now);
        // The first answer does not have a status in the documentation's example.
        if let Some(b) = body.as_object_mut() {
            b.remove("status");
        }
        self.book.pages.push(page.id.clone());
        self.pay_pages.all.push(page);
        self.keep(key, request, now, (201, body))
    }

    /// `GET /paymentLinks/{id}`.
    pub fn read_page(&self, id: &str, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        match self.pay_pages.all.iter().find(|p| p.id == id) {
            Some(p) => (200, p.body(self.pay_pages.habits, now)),
            None => no(404, "704", "Payment link not found"),
        }
    }

    /// `PATCH /paymentLinks/{id}`, which can only end a page.
    pub fn close_page(&mut self, id: &str, request: &Value, now: DateTime<Utc>) -> Said {
        let next = self.next_for(CLOSE);
        if next == Some(Next::LoseRequest) {
            return None;
        }
        let said = self.page_closed(id, request, now);
        (next != Some(Next::LoseAnswer)).then_some(said)
    }

    fn page_closed(&mut self, id: &str, request: &Value, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if request["status"] != "expired" {
            return no(422, "1003", "Invalid status");
        }
        let habits = self.pay_pages.habits;
        let Some(p) = self.pay_pages.all.iter_mut().find(|p| p.id == id) else { return no(404, "704", "Payment link not found") };
        if p.done {
            return no(422, "1004", "Payment link is already completed");
        }
        p.closed = true;
        (200, p.body(habits, now))
    }

    /// What the payer does on the page. It is refused when the page would not let them.
    pub(crate) fn on_page(&mut self, url: &str, how: OnPage, now: DateTime<Utc>) -> Result<(), String> {
        let at = self.pay_pages.all.iter().position(|p| url.ends_with(&p.id)).ok_or("there is no such page")?;
        let p = &mut self.pay_pages.all[at];
        if how == OnPage::Confirms {
            p.begun = p.begun.checked_sub(1).ok_or("nothing was begun on this page")?;
        } else if p.done || p.closed || now >= p.ends {
            return Err("this page is closed".into());
        }
        let state = match how {
            OnPage::Begins => {
                p.begun += 1;
                return Ok(());
            }
            OnPage::Refused => State::Refused,
            OnPage::PaysByDebit => State::Pending,
            OnPage::Pays | OnPage::Confirms => State::Taken,
        };
        p.done |= state != State::Refused;
        let (request, asked_by) = (p.request.clone(), p.asked_by.clone());
        let c = Charge {
            psp: self.number(),
            merchant: text(&request, "/merchantAccount"),
            reference: text(&request, "/reference"),
            // Whoever has the link can pay. Whose bill it is, only the merchant knows.
            shopper: String::new(),
            token: PAGE.into(),
            amount: request.pointer("/amount/value").and_then(Value::as_i64).unwrap_or(0),
            currency: text(&request, "/amount/currency"),
            method: if state == State::Pending { "sepadirectdebit" } else { "visa" }.into(),
            state,
            asked_by,
            at: now,
        };
        self.book.charges.push(c.clone());
        if state == State::Taken {
            self.moved(&c, "", "Settled", c.amount, now);
        }
        // A debit is heard of when it arrives.
        if state != State::Pending {
            let (success, reason) = if state == State::Taken { (true, "") } else { (false, "Refused") };
            self.tell(&c, "AUTHORISATION", &c.psp, About { original: "", reference: &c.reference, amount: c.amount, success, reason }, now);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bank::Event;

    fn open(habits: Habits) -> (Bank, String, String) {
        let (mut b, now) = (Bank::default(), Utc::now());
        b.happen(Event::PageHabits(habits), now).unwrap();
        let ask = json!({ "merchantAccount": "Shop", "amount": { "value": 12_900, "currency": "USD" }, "reference": "BILL", "expiresAt": (now + TimeDelta::hours(1)).to_rfc3339() });
        let (status, said) = b.make_page("key", "one", &ask, now).unwrap();
        assert_eq!(status, 201);
        assert_eq!(b.make_page("key", "one", &ask, now).unwrap().1, said, "the same key gives the same page");
        assert_eq!(b.book.pages.len(), 1);
        (b, text(&said, "/id"), text(&said, "/url"))
    }

    fn says(b: &Bank, id: &str) -> String {
        text(&b.read_page(id, Utc::now()).1, "/status")
    }

    fn does(b: &mut Bank, url: &str, how: OnPage) -> bool {
        b.happen(Event::OnPage { url: url.into(), how }, Utc::now()).is_ok()
    }

    #[test]
    fn a_page_takes_other_tries_and_then_one_payment() {
        let (mut b, id, url) = open(Habits::default());
        assert!(does(&mut b, &url, OnPage::Refused));
        assert_eq!(says(&b, &id), "active");
        assert!(does(&mut b, &url, OnPage::Pays));
        assert_eq!(says(&b, &id), "completed");
        assert!(!does(&mut b, &url, OnPage::Pays));
        assert_eq!(b.outbox.iter().map(|n| (n.success, n.page.clone())).collect::<Vec<_>>(), [(false, Some(id.clone())), (true, Some(id))]);
    }

    #[test]
    fn a_payment_begun_before_a_page_is_closed_can_still_end_well() {
        for remembers_begun in [true, false] {
            let (mut b, id, url) = open(Habits { shows_begun: false, remembers_begun });
            assert!(does(&mut b, &url, OnPage::Begins));
            assert_eq!(says(&b, &id), "active");
            assert_eq!(b.close_page(&id, &json!({ "status": "expired" }), Utc::now()).unwrap().0, 200);
            assert_eq!(says(&b, &id), if remembers_begun { "paymentPending" } else { "expired" });
            assert!(!does(&mut b, &url, OnPage::Pays), "nobody begins on a closed page");
            assert!(does(&mut b, &url, OnPage::Confirms));
            assert_eq!(says(&b, &id), "completed");
        }
    }

    #[test]
    fn a_page_ends_by_itself() {
        let (mut b, id, url) = open(Habits::default());
        let later = Utc::now() + TimeDelta::hours(2);
        assert_eq!(text(&b.read_page(&id, later).1, "/status"), "expired");
        assert!(b.happen(Event::OnPage { url, how: OnPage::Pays }, later).is_err());
    }
}
