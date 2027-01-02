//! The same bank behind the requests of Stripe, written from its public documentation. The release
//! that updates begin from knows no other provider that takes money. What it asks is turned into what
//! `bank` does already, and the answer back.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};

use crate::bank::{Back, Bank, Charge, FRAUD, GONE, Notice, Refund, Said, State, debit, number_in, text};
use crate::page::PAGE;
use crate::world::MERCHANT;

/// A body or a question as it is sent, such as `metadata[harbor_payment]=...`.
pub type Form = BTreeMap<String, String>;

/// Shorter than at the other provider.
const KEYS_LAST: TimeDelta = TimeDelta::hours(24);
/// How long the list of events goes back.
const EVENTS_LAST: TimeDelta = TimeDelta::days(30);

fn of(form: &Form, name: &str) -> String {
    form.get(name).cloned().unwrap_or_default()
}

fn no(status: u16, code: &str, message: &str) -> (u16, Value) {
    (status, json!({ "error": { "type": "invalid_request_error", "code": code, "message": message } }))
}

/// One page of a list, ten things long when nobody says otherwise. The next one begins after the last of this one.
fn one_page(all: Vec<Value>, asked: &Form) -> (u16, Value) {
    let Ok(limit) = asked.get("limit").map_or(Ok(10), |l| l.parse::<usize>()) else { return no(400, "parameter_invalid_integer", "A page holds 1 to 100") };
    if !(1..=100).contains(&limit) {
        return no(400, "parameter_invalid_integer", "A page holds 1 to 100");
    }
    let from = match asked.get("starting_after") {
        None => 0,
        Some(id) => match all.iter().position(|v| text(v, "/id") == *id) {
            Some(n) => n + 1,
            None => return no(400, "resource_missing", "No such thing in this list"),
        },
    };
    let more = all.len() > from + limit;
    (200, json!({ "object": "list", "data": all.into_iter().skip(from).take(limit).collect::<Vec<_>>(), "has_more": more }))
}

/// A no of the bank as this provider says it. Anything it does not say in another way is a bad request.
fn refused((status, body): (u16, Value)) -> (u16, Value) {
    let status = if matches!(status, 401 | 404) { status } else { 400 };
    no(status, "resource_missing", &text(&body, "/message"))
}

/// The header with the signature over a body.
pub fn sign(body: &str, secret: &str, now: DateTime<Utc>) -> String {
    use hmac::{KeyInit, Mac};
    let at = now.timestamp();
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap_or_else(|_| unreachable!("a key can have any length"));
    mac.update(format!("{at}.{body}").as_bytes());
    format!("t={at},v1={}", hex::encode(mac.finalize().into_bytes()))
}

impl Bank {
    fn intent(&self, c: &Charge) -> Value {
        let status = match c.state {
            State::Taken => "succeeded",
            State::Pending => "processing",
            State::Refused => "requires_payment_method",
            State::CaptureFailed | State::Cancelled => "canceled",
        };
        let mut v = json!({
            "id": c.psp, "object": "payment_intent", "status": status, "amount": c.amount, "amount_received": if c.state == State::Taken { c.amount } else { 0 },
            "currency": c.currency.to_lowercase(), "customer": c.shopper, "metadata": { "harbor_payment": c.reference }, "created": c.at.timestamp(),
        });
        if c.state == State::Refused {
            v["last_payment_error"] = self.said_no(c);
        }
        v
    }

    fn said_no(&self, c: &Charge) -> Value {
        let code = self.codes.get(&c.psp).map_or("generic_decline", String::as_str);
        if debit(&c.method) {
            json!({ "type": "card_error", "code": code, "message": "The bank sent it back." })
        } else {
            json!({ "type": "card_error", "code": "card_declined", "decline_code": code, "message": "The card was declined." })
        }
    }

    /// `POST /payment_intents`, for a way to pay that is stored.
    pub fn stripe_charge(&mut self, asked_by: &str, key: &str, form: &Form, now: DateTime<Utc>) -> Said {
        self.keys_last = KEYS_LAST;
        self.at_stripe = true;
        let (token, shopper) = (of(form, "payment_method"), of(form, "customer"));
        let stored = self.stored.iter().find(|s| s.token == token && s.shopper == shopper);
        let kind = if stored.is_some_and(|s| debit(&s.method)) { "us_bank_account" } else { "card" };
        if of(form, "payment_method_types[]") != kind || of(form, "confirm") != "true" || of(form, "off_session") != "true" {
            self.book.misuse.push(format!("a charge of {token} was not asked for as one of a stored {kind}: {form:?}"));
        }
        let first = || self.stored.iter().find(|s| s.token == token).map_or(MERCHANT.to_string(), |s| s.merchant.clone());
        let merchant = self.own_merchant().unwrap_or_else(first);
        let ask = json!({
            "merchantAccount": merchant, "shopperReference": shopper, "reference": of(form, "metadata[harbor_payment]"), "paymentMethod": { "storedPaymentMethodId": token },
            "amount": { "value": of(form, "amount").parse::<i64>().unwrap_or(0), "currency": of(form, "currency").to_uppercase() },
        });
        let (status, body) = self.pay(asked_by, key, &ask, now)?;
        if status != 200 {
            return Some(refused((status, body)));
        }
        let psp = text(&body, "/pspReference");
        let Some(mut c) = self.book.charges.iter().find(|c| c.psp == psp).cloned() else { return Some(no(500, "api_error", "The charge is gone")) };
        // Asked again under its key, a charge is answered as it was then, whatever became of it.
        c.state = match text(&body, "/resultCode").as_str() {
            "Authorised" => State::Taken,
            "Received" => State::Pending,
            _ => State::Refused,
        };
        if c.state == State::Refused {
            let mut error = self.said_no(&c);
            error["payment_intent"] = self.intent(&c);
            return Some((402, json!({ "error": error })));
        }
        Some((200, self.intent(&c)))
    }

    /// `GET /payment_intents`, the newest first.
    pub fn stripe_charges(&self, asked: &Form) -> Said {
        if let Some(refused_keys) = self.refuses_keys() {
            return Some(refused(refused_keys));
        }
        if self.silent_about(asked.get("customer")) {
            return None;
        }
        let (since, customer) = (of(asked, "created[gte]").parse::<i64>().unwrap_or(0), asked.get("customer"));
        let theirs = |c: &&Charge| c.at.timestamp() >= since && customer.is_none_or(|x| *x == c.shopper);
        let data: Vec<Value> = self.book.charges.iter().rev().filter(theirs).filter(|c| self.in_own_book(c)).map(|c| self.intent(c)).collect();
        Some(one_page(data, asked))
    }

    /// `POST /refunds`.
    pub fn stripe_refund(&mut self, key: &str, form: &Form, now: DateTime<Utc>) -> (u16, Value) {
        self.keys_last = KEYS_LAST;
        let ask = json!({ "amount": { "value": of(form, "amount").parse::<i64>().unwrap_or(0) }, "reference": of(form, "metadata[harbor_refund]") });
        let (status, body) = self.refund(&of(form, "payment_intent"), key, &ask, now);
        let psp = text(&body, "/pspReference");
        if status != 201 {
            return refused((status, body));
        }
        if self.book.refunds.iter().any(|r| r.psp == psp && r.state == Back::Refused) {
            // Here the answer says it, and there is no refund that a notice could be about.
            self.outbox.retain(|n| n.psp != psp);
            self.said.retain(|n| n.psp != psp);
            return no(400, "charge_already_refunded", "The refund is more than what is left of the charge");
        }
        (200, self.refund_as_said(&psp))
    }

    fn refund_as_said(&self, psp: &str) -> Value {
        let Some(r) = self.book.refunds.iter().find(|r| r.psp == psp) else { return Value::Null };
        let status = if matches!(r.state, Back::Returned | Back::Refused) { "failed" } else { "succeeded" };
        json!({ "id": r.psp, "object": "refund", "created": r.at.timestamp(), "status": status, "amount": r.amount, "payment_intent": r.payment, "metadata": { "harbor_refund": r.reference } })
    }

    /// `GET /refunds`, of one payment or of all, the newest first.
    pub fn stripe_refunds(&self, asked: &Form) -> (u16, Value) {
        if let Some(refused_keys) = self.refuses_keys() {
            return refused(refused_keys);
        }
        let (since, payment) = (of(asked, "created[gte]").parse::<i64>().unwrap_or(0), asked.get("payment_intent"));
        if payment.is_none() && self.refunds_unread {
            return no(500, "api_error", "The list cannot be read now");
        }
        let known = |r: &&Refund| self.book.charges.iter().any(|c| c.psp == r.payment && self.in_own_book(c));
        let theirs = |r: &&Refund| r.at.timestamp() >= since && payment.is_none_or(|p| *p == r.payment);
        one_page(self.book.refunds.iter().rev().filter(theirs).filter(known).map(|r| self.refund_as_said(&r.psp)).collect(), asked)
    }

    /// `POST /checkout/sessions`: a page on which something is stored, or a bill is paid.
    pub fn stripe_page(&mut self, asked_by: &str, key: &str, form: &Form, now: DateTime<Utc>) -> Said {
        self.keys_last = KEYS_LAST;
        let (status, body) = if of(form, "mode") == "setup" {
            if let Some(refused_keys) = self.refuses_keys() {
                return Some(refused(refused_keys));
            }
            if of(form, "success_url").is_empty() || form.get("customer").is_some_and(|c| !self.stored.iter().any(|s| s.shopper == *c)) {
                return Some(no(400, "resource_missing", "No success_url, or no such customer"));
            }
            let reference = of(form, "client_reference_id");
            let shopper = form.get("customer").cloned().unwrap_or_else(|| format!("CUS{reference}"));
            let ask = json!({
                "merchantAccount": MERCHANT, "shopperReference": shopper, "returnUrl": of(form, "success_url"), "reference": reference,
                "amount": { "currency": of(form, "currency").to_uppercase() },
            });
            self.store_page(key, &ask, now)
        } else {
            let ends = of(form, "expires_at").parse().ok().and_then(|t| DateTime::from_timestamp(t, 0)).unwrap_or(now);
            if !self.knows(key) && (ends < now + TimeDelta::minutes(30) || ends > now + TimeDelta::hours(24)) {
                return Some(no(400, "parameter_invalid", "expires_at must be between 30 minutes and 24 hours from now"));
            }
            let price = "line_items[0][price_data]";
            let ask = json!({
                "merchantAccount": MERCHANT, "reference": of(form, "payment_intent_data[metadata][harbor_payment]"), "expiresAt": ends.to_rfc3339(), "reusable": false,
                "amount": { "value": of(form, &format!("{price}[unit_amount]")).parse::<i64>().unwrap_or(0), "currency": of(form, &format!("{price}[currency]")).to_uppercase() },
            });
            self.make_page(asked_by, key, &ask, now)?
        };
        Some(if status == 201 {
            (200, json!({ "id": body["id"], "object": "checkout.session", "url": body["url"], "status": "open" }))
        } else {
            refused((status, body))
        })
    }

    /// `GET /checkout/sessions/{id}` of a page on which a bill is paid, with the payment in it.
    pub fn stripe_page_now(&self, id: &str, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(page) = self.stored_page(id) {
            return (200, page);
        }
        let (status, page) = self.read_page(id, now);
        if status != 200 {
            return refused((status, page));
        }
        let reference = text(&page, "/reference");
        let paid = self.book.charges.iter().rev().find(|c| c.token == PAGE && c.reference == reference);
        let (said, payment) = match text(&page, "/status").as_str() {
            "completed" => ("complete", paid.map(|c| self.intent(c))),
            "expired" => ("expired", None),
            "paymentPending" => ("open", Some(json!({ "id": format!("PI{id}"), "status": "requires_action" }))),
            _ => ("open", None),
        };
        (200, json!({ "id": id, "object": "checkout.session", "status": said, "url": page["url"], "payment_intent": payment }))
    }

    /// `POST /checkout/sessions/{id}/expire`.
    pub fn stripe_close_page(&mut self, id: &str, now: DateTime<Utc>) -> Said {
        let (status, body) = self.close_page(id, &json!({ "status": "expired" }), now)?;
        Some(if status == 200 { self.stripe_page_now(id, now) } else { refused((status, body)) })
    }

    /// `GET /setup_intents/{id}`: what somebody stored on a page.
    pub fn stripe_stored(&self, id: &str) -> (u16, Value) {
        let Some(s) = id.strip_prefix("seti_").and_then(|token| self.stored.iter().find(|s| s.token == token)) else {
            return no(404, "resource_missing", "No such setup intent");
        };
        let mut method = json!({ "id": s.token });
        if debit(&s.method) {
            method["us_bank_account"] = json!({ "last4": s.last_four, "fingerprint": format!("fp_{}", s.token) });
        } else {
            method["card"] = json!({ "brand": s.method, "last4": s.last_four, "exp_month": 12, "exp_year": 2099 });
        }
        (200, json!({ "id": id, "object": "setup_intent", "status": "succeeded", "payment_method": method }))
    }

    /// All it told of what whoever asks may see, the newest first, for as long as it keeps that.
    fn told(&self, since: i64, now: DateTime<Utc>) -> Vec<Value> {
        let since = since.max((now - EVENTS_LAST).timestamp());
        let own = |n: &&Notice| self.own_merchant().is_none_or(|m| m == n.merchant) && n.at.timestamp() >= since;
        self.said.iter().rev().filter(own).map(|n| self.stripe_letter(n)).collect()
    }

    /// `GET /events`, `/disputes` and `/radar/early_fraud_warnings`.
    pub fn stripe_told(&self, what: &str, asked: &[(String, String)], now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused_keys) = self.refuses_keys() {
            return refused(refused_keys);
        }
        let since = asked.iter().find(|(k, _)| k == "created[gte]").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
        let types: Vec<&str> = asked.iter().filter(|(k, _)| k == "types[]").map(|(_, v)| v.as_str()).collect();
        let data: Vec<Value> = if what == "events" {
            self.told(since, now).into_iter().filter(|e| types.is_empty() || types.contains(&text(e, "/type").as_str())).collect()
        } else {
            self.things(what, now).into_iter().filter(|v| v["created"].as_i64().unwrap_or(0) >= since).collect()
        };
        (200, json!({ "object": "list", "data": data, "has_more": false }))
    }

    /// Each dispute or report of fraud as it stands now. These are kept for as long as the account is there.
    fn things(&self, what: &str, now: DateTime<Utc>) -> Vec<Value> {
        let kind = if what == "disputes" { "charge.dispute." } else { "radar.early_fraud_warning." };
        let mut out: Vec<Value> = Vec::new();
        for n in self.said.iter().rev().filter(|n| self.own_merchant().is_none_or(|m| m == n.merchant) && n.at <= now) {
            let letter = self.stripe_letter(n);
            if !text(&letter, "/type").starts_with(kind) || out.iter().any(|v| text(v, "/id") == n.psp) {
                continue;
            }
            let mut thing = letter["data"]["object"].clone();
            let first = self.said.iter().find(|f| f.psp == n.psp).unwrap_or(n);
            thing["created"] = first.at.timestamp().into();
            out.push(thing);
        }
        out
    }

    /// One thing by its number: `GET /disputes/{id}`, `/refunds/{id}` or `/radar/early_fraud_warnings/{id}`.
    pub fn stripe_thing(&self, what: &str, id: &str, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused_keys) = self.refuses_keys() {
            return refused(refused_keys);
        }
        let found = match what {
            "refunds" => Some(self.refund_as_said(id)).filter(|r| !r.is_null()),
            _ => self.things(what, now).into_iter().find(|v| text(v, "/id") == id),
        };
        found.map_or_else(|| no(404, "resource_missing", "There is no such thing"), |v| (200, v))
    }

    /// A page on which something was stored, as its notice shows it.
    fn stored_page(&self, id: &str) -> Option<Value> {
        self.said
            .iter()
            .rev()
            .find(|n| n.stored.as_ref().is_some_and(|(token, _)| id == format!("cs_{token}")))
            .map(|n| self.stripe_letter(n)["data"]["object"].clone())
    }

    /// A notice as this provider sends it. Sent again, it has the same number.
    pub fn stripe_letter(&self, n: &Notice) -> Value {
        let dispute = |status: &str| {
            json!({
                "id": n.psp, "object": "dispute", "amount": n.amount, "currency": n.currency.to_lowercase(), "status": status,
                "payment_intent": self.book.disputes.iter().find(|d| d.psp == n.psp).map(|d| &d.payment), "reason": self.codes.get(&n.psp),
            })
        };
        let payment = || {
            let c = self.book.charges.iter().find(|c| c.psp == n.psp);
            c.map_or(Value::Null, |c| self.intent(&Charge { state: if n.success { State::Taken } else { State::Refused }, ..c.clone() }))
        };
        let under_way = || {
            let c = self.book.charges.iter().find(|c| c.psp == n.psp);
            c.map_or(Value::Null, |c| self.intent(&Charge { state: State::Pending, ..c.clone() }))
        };
        let (kind, object) = match (n.event.as_str(), &n.stored) {
            (GONE, Some((token, last_four))) => (
                "payment_method.detached",
                json!({ "id": token, "object": "payment_method", "customer": null, "card": { "brand": n.method, "last4": last_four } }),
            ),
            (FRAUD, _) => (
                "radar.early_fraud_warning.created",
                json!({ "id": n.psp, "object": "radar.early_fraud_warning", "payment_intent": n.original, "fraud_type": "made_with_stolen_card", "actionable": true }),
            ),
            ("AUTHORISATION", Some((token, _))) => {
                let page = json!({ "id": format!("cs_{token}"), "object": "checkout.session", "mode": "setup", "status": "complete", "client_reference_id": n.reference, "customer": n.shopper, "setup_intent": format!("seti_{token}") });
                ("checkout.session.completed", page)
            }
            ("PENDING", _) => ("payment_intent.processing", under_way()),
            ("AUTHORISATION", None) if n.success => ("payment_intent.succeeded", payment()),
            ("AUTHORISATION", None) => ("payment_intent.payment_failed", payment()),
            ("CHARGEBACK", _) => ("charge.dispute.created", dispute("needs_response")),
            ("DISPUTE_DEFENSE_PERIOD_ENDED", _) => ("charge.dispute.closed", dispute("lost")),
            ("CHARGEBACK_REVERSED", _) => ("charge.dispute.closed", dispute("won")),
            ("REFUND", _) => ("refund.updated", self.refund_as_said(&n.psp)),
            ("REFUND_FAILED" | "REFUNDED_REVERSED", _) => ("refund.failed", self.refund_as_said(&n.psp)),
            ("REPORT_AVAILABLE", _) => ("payout.paid", number_in(&n.psp).map_or(Value::Null, |batch| self.payout_by_number(batch))),
            _ => ("account.updated", json!({})),
        };
        json!({ "id": format!("evt_{}_{}", n.psp, n.event), "object": "event", "type": kind, "created": n.at.timestamp(), "data": { "object": object } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bank::{Event, Next, Stored};

    fn form(all: &[(&str, &str)]) -> Form {
        all.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }

    fn bank(method: &str) -> Bank {
        let mut b = Bank::default();
        let stored = Stored { merchant: MERCHANT.into(), shopper: "S1".into(), token: "T1".into(), method: method.into(), last_four: "1001".into() };
        b.happen(Event::Store(stored), Utc::now()).unwrap();
        b
    }

    fn charge(kind: &str) -> Form {
        form(&[
            ("amount", "12900"),
            ("currency", "usd"),
            ("payment_method", "T1"),
            ("customer", "S1"),
            ("payment_method_types[]", kind),
            ("confirm", "true"),
            ("off_session", "true"),
            ("metadata[harbor_payment]", "pay1"),
        ])
    }

    #[test]
    fn a_key_gives_the_first_answer_for_a_day() {
        let (mut b, now) = (bank("visa"), Utc::now());
        let (status, first) = b.stripe_charge("key", "one", &charge("card"), now).unwrap();
        assert_eq!((status, text(&first, "/status").as_str(), first["amount_received"].as_i64()), (200, "succeeded", Some(12_900)));
        assert_eq!(b.stripe_charge("key", "one", &charge("card"), now + TimeDelta::hours(23)).unwrap().1, first);
        assert_eq!(b.book.charges.len(), 1);
        b.stripe_charge("key", "one", &charge("card"), now + TimeDelta::hours(25)).unwrap();
        assert_eq!(b.book.charges.len(), 2, "the key is forgotten by then");
        assert!(b.book.misuse.is_empty(), "{:?}", b.book.misuse);
        let found = b.stripe_charges(&form(&[("customer", "S1"), ("created[gte]", "0")])).unwrap().1;
        assert_eq!(text(&found, "/data/0/metadata/harbor_payment"), "pay1");
    }

    #[test]
    fn a_list_of_payments_is_read_page_after_page() {
        let (mut b, now) = (bank("visa"), Utc::now());
        for n in 0..130 {
            b.stripe_charge("key", &n.to_string(), &charge("card"), now).unwrap();
        }
        assert_eq!(b.stripe_charges(&Form::new()).unwrap().1["data"].as_array().unwrap().len(), 10);
        let (mut names, mut after) = (std::collections::BTreeSet::new(), None::<String>);
        for (many, more) in [(100, true), (30, false)] {
            let mut asked = form(&[("limit", "100")]);
            asked.extend(after.take().map(|a| ("starting_after".to_string(), a)));
            let (status, body) = b.stripe_charges(&asked).unwrap();
            let page = body["data"].as_array().unwrap();
            assert_eq!((status, page.len(), &body["has_more"]), (200, many, &json!(more)));
            names.extend(page.iter().map(|v| text(v, "/id")));
            after = page.last().map(|v| text(v, "/id"));
        }
        assert_eq!(names.len(), 130);
        assert_eq!(b.stripe_charges(&form(&[("starting_after", "nobody")])).unwrap().0, 400);
        assert_eq!(b.stripe_charges(&form(&[("limit", "101")])).unwrap().0, 400);
    }

    #[test]
    fn all_refunds_are_listed_unless_that_list_cannot_be_read() {
        let (mut b, now) = (bank("visa"), Utc::now());
        b.stripe_charge("key", "one", &charge("card"), now).unwrap();
        let payment = b.book.charges[0].psp.clone();
        let back = form(&[("payment_intent", &payment), ("amount", "4000"), ("metadata[harbor_refund]", "back1")]);
        assert_eq!(b.stripe_refund("r", &back, now).0, 200);
        let all = b.stripe_refunds(&Form::new()).1;
        assert_eq!((text(&all, "/data/0/metadata/harbor_refund").as_str(), all["data"][0]["amount"].as_i64()), ("back1", Some(4_000)));
        let later = (now + TimeDelta::hours(1)).timestamp().to_string();
        assert!(b.stripe_refunds(&form(&[("created[gte]", &later)])).1["data"].as_array().unwrap().is_empty());
        b.happen(Event::RefundsUnread(true), now).unwrap();
        assert_eq!(b.stripe_refunds(&Form::new()).0, 500);
        assert_eq!(b.stripe_refunds(&form(&[("payment_intent", &payment)])).0, 200);
        b.happen(Event::RefundsUnread(false), now).unwrap();
        assert_eq!(b.stripe_refunds(&Form::new()).0, 200);
    }

    #[test]
    fn nothing_is_heard_of_a_silent_charge_until_it_is_said() {
        for arrives in [false, true] {
            let (mut b, now) = (bank("visa"), Utc::now());
            let token = of(&charge("card"), "payment_method");
            b.happen(Event::Silent { token: token.clone(), arrives }, now).unwrap();
            for _ in 0..9 {
                assert_eq!(b.stripe_charge("k", "a", &charge("card"), now), None);
                assert_eq!(b.stripe_charges(&Form::new()), None);
                assert_eq!(b.book.charges.len(), usize::from(arrives));
            }
            b.happen(Event::Speaks { token }, now).unwrap();
            let there = b.stripe_charges(&Form::new()).unwrap().1;
            assert_eq!(there["data"].as_array().unwrap().len(), usize::from(arrives));
            assert_eq!(b.stripe_charge("k", "a", &charge("card"), now).unwrap().0, 200);
            assert_eq!(b.book.charges.len(), 1);
        }
    }

    #[test]
    fn what_nobody_was_told_is_in_the_lists() {
        let (mut b, now) = (bank("visa"), Utc::now());
        let payment = text(&b.stripe_charge("k", "a", &charge("card"), now).unwrap().1, "/id");
        b.happen(Event::Chargeback { payment: payment.clone(), reason: "fraudulent".into() }, now).unwrap();
        b.happen(Event::FraudReported { payment: payment.clone() }, now).unwrap();
        b.happen(Event::NoticesLost, now).unwrap();
        assert!(b.outbox.is_empty());
        let asked = |types: &[&str]| types.iter().map(|t| ("types[]".to_string(), (*t).to_string())).collect::<Vec<_>>();
        let list = |b: &Bank, what: &str, types: &[&str], at| b.stripe_told(what, &asked(types), at).1["data"].as_array().unwrap().clone();
        let events = list(&b, "events", &["charge.dispute.created", "radar.early_fraud_warning.created"], now);
        assert_eq!(events.iter().map(|e| text(e, "/type")).collect::<Vec<_>>(), ["radar.early_fraud_warning.created", "charge.dispute.created"]);
        assert_eq!(list(&b, "events", &[], now + TimeDelta::days(31)).len(), 0, "events are kept for a while only");
        b.happen(Event::DisputeWon { payment: payment.clone() }, now).unwrap();
        let disputes = list(&b, "disputes", &[], now + TimeDelta::days(31));
        assert_eq!((disputes.len(), text(&disputes[0], "/status").as_str(), text(&disputes[0], "/payment_intent")), (1, "won", payment));
        assert_eq!(b.stripe_thing("disputes", &text(&disputes[0], "/id"), now).1, disputes[0]);
        assert_eq!(b.stripe_thing("refunds", "none", now).0, 404);
    }

    #[test]
    fn a_no_says_why() {
        let (mut b, now) = (bank("visa"), Utc::now());
        b.happen(Event::Next { token: "T1".into(), what: vec![Next::Refuse("stolen_card".into())] }, now).unwrap();
        let (status, said) = b.stripe_charge("key", "one", &charge("card"), now).unwrap();
        assert_eq!((status, text(&said, "/error/decline_code").as_str()), (402, "stolen_card"));
        let letter = b.stripe_letter(&b.outbox[0]);
        assert_eq!(text(&letter, "/type"), "payment_intent.payment_failed");
        assert_eq!(text(&letter, "/data/object/last_payment_error/decline_code"), "stolen_card");
    }

    #[test]
    fn a_debit_ends_later() {
        let (mut b, now) = (bank("ach"), Utc::now());
        let (_, said) = b.stripe_charge("key", "one", &charge("us_bank_account"), now).unwrap();
        assert_eq!(text(&said, "/status"), "processing");
        let payment = text(&said, "/id");
        let first = b.stripe_letter(&b.outbox[0]);
        assert_eq!((text(&first, "/type"), text(&first, "/data/object/status")), ("payment_intent.processing".into(), "processing".into()));
        assert_eq!(text(&first, "/data/object/metadata/harbor_payment"), "pay1");
        b.happen(Event::DebitFails { payment: payment.clone(), code: "debit_not_authorized".into() }, now).unwrap();
        assert_eq!(b.book.charges[0].state, State::Refused);
        assert_eq!(text(&b.stripe_letter(b.outbox.last().unwrap()), "/data/object/last_payment_error/code"), "debit_not_authorized");
        assert!(b.happen(Event::Settle { payment }, now).is_err());
        assert!(b.book.misuse.is_empty(), "{:?}", b.book.misuse);
    }

    #[test]
    fn a_dispute_names_its_payment_from_beginning_to_end() {
        let (mut b, now) = (bank("visa"), Utc::now());
        let payment = text(&b.stripe_charge("key", "one", &charge("card"), now).unwrap().1, "/id");
        b.outbox.clear();
        b.happen(Event::Chargeback { payment: payment.clone(), reason: "fraudulent".into() }, now).unwrap();
        b.happen(Event::DisputeWon { payment: payment.clone() }, now).unwrap();
        let said: Vec<Value> = b.outbox.iter().map(|n| b.stripe_letter(n)).collect();
        for (letter, status) in said.iter().zip(["needs_response", "won"]) {
            assert_eq!(text(letter, "/data/object/status"), status);
            assert_eq!(text(letter, "/data/object/payment_intent"), payment);
            assert_eq!(text(letter, "/data/object/reason"), "fraudulent");
        }
        assert_ne!(said[0]["id"], said[1]["id"]);
    }

    #[test]
    fn a_page_is_paid_once_and_something_is_stored_on_another() {
        let (mut b, now) = (bank("visa"), Utc::now());
        let ends = (now + TimeDelta::hours(2)).timestamp().to_string();
        let ask = form(&[
            ("mode", "payment"),
            ("line_items[0][price_data][currency]", "usd"),
            ("line_items[0][price_data][unit_amount]", "12900"),
            ("payment_intent_data[metadata][harbor_payment]", "pay1"),
            ("expires_at", &ends),
        ]);
        let (status, page) = b.stripe_page("key", "one", &ask, now).unwrap();
        assert_eq!(status, 200, "{page}");
        let id = text(&page, "/id");
        assert_eq!(text(&b.stripe_page_now(&id, now).1, "/status"), "open");
        b.happen(Event::OnPage { url: text(&page, "/url"), how: crate::page::OnPage::Pays }, now).unwrap();
        let paid = b.stripe_page_now(&id, now).1;
        assert_eq!((text(&paid, "/status").as_str(), text(&paid, "/payment_intent/status").as_str()), ("complete", "succeeded"));
        assert_eq!(b.stripe_close_page(&id, now).unwrap().0, 400);

        let store =
            |customer| form(&[("mode", "setup"), ("currency", "usd"), ("client_reference_id", "set1"), ("customer", customer), ("success_url", "http://here")]);
        assert_eq!(b.stripe_page("key", "two", &store("S2"), now).unwrap().0, 400, "nobody knows this customer");
        assert_eq!(b.stripe_page("key", "three", &store("S1"), now).unwrap().0, 200);
        b.happen(Event::StoredOnPage { token: "T2".into(), method: "visa".into(), last_four: "2001".into() }, now).unwrap();
        let letter = b.stripe_letter(b.outbox.last().unwrap());
        assert_eq!(text(&letter, "/type"), "checkout.session.completed");
        assert_eq!(text(&b.stripe_stored(&text(&letter, "/data/object/setup_intent")).1, "/payment_method/card/last4"), "2001");
    }
}
