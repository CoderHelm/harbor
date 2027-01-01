//! What the provider pays out, and how Stripe tells it: page after page, the newest first, and nothing by itself.

use chrono::{DateTime, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::bank::{Bank, Book, Charge, Move, debit};
use crate::world::MERCHANT;

/// The most that one page holds, whatever was asked for.
const PAGE: usize = 100;
/// What is on a page when nobody says how much.
const USUAL: usize = 10;

/// What the provider keeps or adds beside the payments of Harbor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Beside {
    Fee,
    /// Something that is about no payment and is no fee.
    Other,
    /// A payment that another system asked for at the same account.
    Elsewhere,
}

/// So many equal sums that moved beside the payments of Harbor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    pub what: Beside,
    /// Below zero when it left the merchant.
    pub amount: i64,
    pub many: usize,
    /// The payout it was part of, once there was one.
    pub batch: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaidOut {
    pub batch: u32,
    pub merchant: String,
    pub currency: String,
    pub at: DateTime<Utc>,
    /// So much more was paid out than its lines come to.
    pub differs: i64,
}

impl PaidOut {
    pub fn name(&self) -> String {
        format!("po_{}", self.batch)
    }
}

/// What a story does to the payouts and to the pages that tell of them. The first page is page 0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfPayouts {
    Beside {
        what: Beside,
        amount: i64,
        many: usize,
    },
    /// The next payout is for so much more than its lines come to.
    Differs(i64),
    /// So many payouts in one moment, each for one sum of another system.
    Many {
        payouts: usize,
        amount: i64,
    },
    /// The next requests for this page and those after it are answered with this, or not at all when it is 0.
    Fails {
        list: List,
        page: usize,
        status: u16,
        times: u32,
    },
    /// The next request for this page has its answer made and does not get it yet. Those that come later do.
    Stands {
        list: List,
        page: usize,
    },
    /// Whoever waits for a page gets what was made for them.
    GoesOn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum List {
    Payouts,
    /// What is in a payout.
    Lines,
}

/// A page somebody asked for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PageAsked {
    pub list: List,
    /// The payout whose lines were asked for.
    pub of: String,
    pub page: usize,
    pub status: u16,
}

#[derive(Default)]
pub struct Paying {
    differs: i64,
    fails: Option<(List, usize, u16, u32)>,
    stands: Option<(List, usize)>,
    /// How often those who wait were let go.
    goes: u64,
    pub asked: Vec<PageAsked>,
}

/// One line of a payout, the oldest first.
enum Line<'a> {
    Moved(&'a Move),
    Beside(&'a Cost),
    /// The payout itself, which Stripe lists among its own lines.
    Whole,
}

/// A page, and whether its answer has to wait until those who wait were let go more often than this.
pub struct Told {
    pub said: Option<(u16, Value)>,
    pub waits_after: Option<u64>,
}

impl Book {
    fn lines(&self, batch: u32) -> Vec<Line<'_>> {
        let moved = self.moves.iter().filter(|m| m.batch == Some(batch)).map(Line::Moved);
        let beside = self.costs.iter().filter(|c| c.batch == Some(batch)).flat_map(|c| (0..c.many).map(move |_| Line::Beside(c)));
        moved.chain(beside).chain([Line::Whole]).collect()
    }

    /// What reached the bank with a payout.
    pub fn net(&self, p: &PaidOut) -> i64 {
        let moved: i64 = self.moves.iter().filter(|m| m.batch == Some(p.batch)).map(|m| m.amount - m.fee).sum();
        let beside: i64 = self.costs.iter().filter(|c| c.batch == Some(p.batch)).map(|c| c.amount * c.many as i64).sum();
        moved + beside + p.differs
    }

    /// Every line of a payout but the payout itself: its number, what moved and what was kept of it.
    pub fn told_of(&self, p: &PaidOut) -> Vec<(String, i64, i64)> {
        let lines = self.lines(p.batch).into_iter().enumerate();
        lines
            .filter_map(|(n, l)| match l {
                Line::Moved(m) => Some((number_of(p.batch, n), m.amount, m.fee)),
                Line::Beside(c) => Some((number_of(p.batch, n), c.amount, 0)),
                Line::Whole => None,
            })
            .collect()
    }

    fn payout(&self, p: &PaidOut) -> Value {
        json!({
            "id": p.name(), "object": "payout", "amount": self.net(p), "currency": p.currency.to_lowercase(), "status": "paid", "automatic": true,
            "created": p.at.timestamp(), "arrival_date": day(p), "balance_transaction": number_of(p.batch, self.lines(p.batch).len() - 1),
        })
    }

    fn line(&self, p: &PaidOut, n: usize, line: &Line, whole: bool) -> Value {
        let about = |psp: &str| self.charges.iter().find(|c| c.psp == psp);
        let by_debit = |c: Option<&Charge>| c.is_some_and(|c| debit(&c.method));
        let (kind, amount, fee, at, source) = match line {
            Line::Moved(m) => {
                let slow = by_debit(about(&m.psp));
                let (kind, source) = match m.kind.as_str() {
                    "Settled" => {
                        (if slow { "payment" } else { "charge" }, json!({ "id": format!("ch_{}", m.psp), "object": "charge", "payment_intent": m.psp }))
                    }
                    "Refunded" => (if slow { "payment_refund" } else { "refund" }, json!({ "id": m.by, "object": "refund", "payment_intent": m.psp })),
                    "RefundNotCleared" => ("refund_failure", json!({ "id": m.by, "object": "refund", "payment_intent": m.psp })),
                    _ => ("adjustment", json!({ "id": m.by, "object": "dispute", "payment_intent": m.psp })),
                };
                (kind, m.amount, m.fee, m.at, source)
            }
            Line::Beside(c) => {
                let elsewhere = format!("elsewhere_{}_{n}", p.batch);
                let (kind, source) = match c.what {
                    Beside::Fee => ("stripe_fee", Value::Null),
                    Beside::Other => ("contribution", Value::Null),
                    Beside::Elsewhere => {
                        ("charge", json!({ "id": format!("ch_{elsewhere}"), "object": "charge", "payment_intent": format!("pi_{elsewhere}") }))
                    }
                };
                (kind, c.amount, 0, p.at, source)
            }
            Line::Whole => ("payout", -self.net(p), 0, p.at, self.payout(p)),
        };
        let source = if whole { source } else { source["id"].clone() };
        json!({
            "id": number_of(p.batch, n), "object": "balance_transaction", "type": kind, "amount": amount, "fee": fee, "net": amount - fee,
            "currency": p.currency.to_lowercase(), "created": at.timestamp(), "status": "available", "source": source,
        })
    }
}

fn number_of(batch: u32, n: usize) -> String {
    format!("txn_{batch}_{n}")
}

fn day(p: &PaidOut) -> i64 {
    p.at.date_naive().and_time(NaiveTime::MIN).and_utc().timestamp()
}

fn no(status: u16, code: &str, message: &str) -> (u16, Value) {
    (status, json!({ "error": { "type": "invalid_request_error", "code": code, "message": message } }))
}

impl Bank {
    pub(crate) fn of_payouts(&mut self, what: OfPayouts, now: DateTime<Utc>) {
        match what {
            OfPayouts::Beside { what, amount, many } => self.book.costs.push(Cost { what, amount, many, batch: None }),
            OfPayouts::Differs(by) => self.paying.differs = by,
            OfPayouts::Many { payouts, amount } => {
                for _ in 0..payouts {
                    let batch = Some(self.paid_out(MERCHANT, "USD", now));
                    self.book.costs.push(Cost { what: Beside::Elsewhere, amount, many: 1, batch });
                }
            }
            OfPayouts::Fails { list, page, status, times } => self.paying.fails = Some((list, page, status, times)),
            OfPayouts::Stands { list, page } => self.paying.stands = Some((list, page)),
            OfPayouts::GoesOn => {
                self.paying.stands = None;
                self.paying.goes += 1;
            }
        }
    }

    /// Writes down a payout and says so. Gives its number.
    fn paid_out(&mut self, merchant: &str, currency: &str, now: DateTime<Utc>) -> u32 {
        self.batches += 1;
        let differs = std::mem::take(&mut self.paying.differs);
        self.book.payouts.push(PaidOut { batch: self.batches, merchant: merchant.into(), currency: currency.into(), at: now, differs });
        self.report_is_ready(self.batches, merchant, currency, now);
        self.batches
    }

    /// Each currency is paid out by itself, and so is each account. What moved beside the payments goes with the first of them.
    pub(crate) fn pay_out(&mut self, now: DateTime<Utc>) -> Result<(), String> {
        // How Stripe names these on a payout is not known here, and a guess would prove nothing.
        let unnamed = ["CaptureFailed", "SettledReversed", "SecondChargeback"];
        if let Some(m) = self.book.moves.iter().find(|m| self.at_stripe && m.batch.is_none() && unnamed.contains(&m.kind.as_str())) {
            return Err(format!("nobody here knows how Stripe pays out {}", m.kind));
        }
        let mut some = false;
        loop {
            let first = self.book.moves.iter().find(|m| m.batch.is_none()).map(|m| m.psp.clone());
            let (merchant, currency) = match first {
                Some(psp) => {
                    let c = &self.book.charges[self.charge_at(&psp)?];
                    (c.merchant.clone(), c.currency.clone())
                }
                None if self.book.costs.iter().any(|c| c.batch.is_none()) => (MERCHANT.into(), "USD".into()),
                None => return if some { Ok(()) } else { Err("nothing moved since the last payout".into()) },
            };
            some = true;
            let batch = self.paid_out(&merchant, &currency, now);
            let Book { charges, moves, costs, .. } = &mut self.book;
            let its = charges.iter().filter(|o| o.currency == currency && o.merchant == merchant).map(|o| o.psp.as_str());
            let its: std::collections::HashSet<&str> = its.collect();
            for m in moves.iter_mut().filter(|m| m.batch.is_none() && its.contains(m.psp.as_str())) {
                m.batch = Some(batch);
            }
            for c in costs.iter_mut().filter(|c| c.batch.is_none()) {
                c.batch = Some(batch);
            }
        }
    }

    /// A payout as its notice shows it.
    pub(crate) fn payout_by_number(&self, batch: u32) -> Value {
        self.book.payouts.iter().find(|p| p.batch == batch).map_or(Value::Null, |p| self.book.payout(p))
    }

    /// How often those who wait for a page were let go.
    pub fn lets_go(&self) -> u64 {
        self.paying.goes
    }

    /// `GET /payouts/{id}`.
    pub fn stripe_payout(&self, id: &str) -> (u16, Value) {
        let found = self.book.payouts.iter().find(|p| p.name() == id && self.may_use(&p.merchant));
        found.map_or_else(|| no(404, "resource_missing", "There is no such payout"), |p| (200, self.book.payout(p)))
    }

    /// `GET /payouts` and `GET /balance_transactions` of one payout.
    pub fn stripe_page_of(&mut self, list: List, asked: &[(String, String)]) -> Told {
        let of = |name: &str| asked.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let limit = of("limit").and_then(|v| v.parse().ok()).unwrap_or(USUAL);
        let (said, from) = self.page_of_list(list, asked, limit);
        let page = from / limit.max(1);
        let mut told = Told { said: Some(said), waits_after: None };
        if let Some((_, _, status, times)) = self.paying.fails.as_mut().filter(|f| f.0 == list && page >= f.1 && f.3 > 0) {
            *times -= 1;
            told.said = (*status != 0).then(|| no(*status, "api_error", "Something went wrong"));
        } else if self.paying.stands.is_some_and(|s| s == (list, page)) {
            self.paying.stands = None;
            told.waits_after = Some(self.paying.goes);
        }
        let status = told.said.as_ref().map_or(0, |s| s.0);
        self.paying.asked.push(PageAsked { list, of: of("payout").unwrap_or_default().into(), page, status });
        told
    }

    /// The page, and how much of the list comes before it.
    fn page_of_list(&self, list: List, asked: &[(String, String)], limit: usize) -> ((u16, Value), usize) {
        let known: &[&str] = match list {
            List::Payouts => &["status", "arrival_date[gte]", "arrival_date[lte]", "limit", "starting_after", "expand[]"],
            List::Lines => &["payout", "limit", "starting_after", "expand[]"],
        };
        if let Some((k, _)) = asked.iter().find(|(k, _)| !known.contains(&k.as_str())) {
            return (no(400, "parameter_unknown", &format!("Nobody here knows {k}")), 0);
        }
        if let Some(refused) = self.refuses_keys() {
            return (no(refused.0, "api_key_expired", "The key is refused"), 0);
        }
        if !(1..=PAGE).contains(&limit) {
            return (no(400, "parameter_invalid_integer", "A page holds 1 to 100"), 0);
        }
        let of = |name: &str| asked.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let mine = self.book.payouts.iter().rev().filter(|p| self.may_use(&p.merchant));
        let (all, wanted): (usize, Box<dyn Fn(usize) -> (String, Value)>) = match list {
            List::Payouts => {
                let at = |name: &str, other: i64| of(name).map_or(Some(other), |v| v.parse().ok());
                let (Some(since), Some(until)) = (at("arrival_date[gte]", i64::MIN), at("arrival_date[lte]", i64::MAX)) else {
                    return (no(400, "parameter_invalid_integer", "A day is a number"), 0);
                };
                let these: Vec<&PaidOut> = mine.filter(|p| (since..=until).contains(&day(p)) && of("status").is_none_or(|s| s == "paid")).collect();
                (these.len(), Box::new(move |n| (these[n].name(), self.book.payout(these[n]))))
            }
            List::Lines => {
                let Some(p) = mine.into_iter().find(|p| of("payout") == Some(&p.name())) else {
                    return (no(404, "resource_missing", "There is no such payout"), 0);
                };
                let (lines, whole) = (self.book.lines(p.batch), of("expand[]") == Some("data.source"));
                let many = lines.len();
                (many, Box::new(move |n| (number_of(p.batch, many - 1 - n), self.book.line(p, many - 1 - n, &lines[many - 1 - n], whole))))
            }
        };
        let from = match of("starting_after") {
            None => 0,
            Some(last) => match (0..all).find(|n| self.is_called(list, last, all, *n, &wanted)) {
                Some(n) => n + 1,
                None => return (no(400, "resource_missing", "Nothing on this list is called that"), 0),
            },
        };
        let until = all.min(from + limit);
        let data: Vec<Value> = (from..until).map(|n| wanted(n).1).collect();
        ((200, json!({ "object": "list", "data": data, "has_more": until < all })), from)
    }

    /// Whether the entry in this place has this name. The lines say their place in their name, so that a long list is not
    /// made again for every page.
    fn is_called(&self, list: List, name: &str, all: usize, n: usize, wanted: &dyn Fn(usize) -> (String, Value)) -> bool {
        match list {
            List::Payouts => wanted(n).0 == name,
            List::Lines => name.rsplit('_').next().and_then(|v| v.parse::<usize>().ok()) == Some(all - 1 - n) && wanted(n).0 == name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(of: &[(&str, &str)]) -> Vec<(String, String)> {
        of.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn page(b: &mut Bank, list: List, of: &[(&str, &str)]) -> (u16, Value) {
        b.stripe_page_of(list, &asked(of)).said.unwrap()
    }

    fn with_lines(many: usize) -> Bank {
        let mut b = Bank::default();
        b.of_payouts(OfPayouts::Beside { what: Beside::Fee, amount: -5, many }, Utc::now());
        b.of_payouts(OfPayouts::Differs(7), Utc::now());
        b.pay_out(Utc::now()).unwrap();
        b
    }

    #[test]
    fn a_payout_is_read_page_after_page() {
        let mut b = with_lines(230);
        let (mut after, mut names, mut sum) = (None::<String>, std::collections::BTreeSet::new(), 0);
        for more in [true, true, false] {
            let mut of = vec![("payout", "po_1"), ("limit", "100"), ("expand[]", "data.source")];
            of.extend(after.as_deref().map(|a| ("starting_after", a)));
            let (status, body) = page(&mut b, List::Lines, &of);
            assert_eq!((status, &body["has_more"]), (200, &json!(more)));
            for v in body["data"].as_array().unwrap() {
                assert!(names.insert(v["id"].as_str().unwrap().to_string()), "{v} came twice");
                sum += if v["type"] == "payout" { 0 } else { v["amount"].as_i64().unwrap() };
            }
            after = body["data"].as_array().unwrap().last().map(|v| v["id"].as_str().unwrap().into());
        }
        assert_eq!((names.len(), sum), (231, -1_150));
        let p = b.book.payouts[0].clone();
        assert_eq!((b.book.net(&p), b.book.told_of(&p).len()), (-1_143, 230));
        assert_eq!(b.paying.asked.iter().map(|a| a.page).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn a_page_fails_or_waits_only_where_it_should() {
        let mut b = with_lines(150);
        let second = [("payout", "po_1"), ("limit", "100"), ("starting_after", "txn_1_51")];
        b.of_payouts(OfPayouts::Fails { list: List::Lines, page: 1, status: 500, times: 1 }, Utc::now());
        assert_eq!(page(&mut b, List::Lines, &second[..2]).0, 200);
        assert_eq!(page(&mut b, List::Lines, &second).0, 500);
        assert_eq!(page(&mut b, List::Lines, &second).0, 200);
        b.of_payouts(OfPayouts::Stands { list: List::Lines, page: 1 }, Utc::now());
        assert_eq!(b.stripe_page_of(List::Lines, &asked(&second)).waits_after, Some(0));
        assert_eq!(b.stripe_page_of(List::Lines, &asked(&second)).waits_after, None);
        b.of_payouts(OfPayouts::GoesOn, Utc::now());
        assert_eq!(b.lets_go(), 1);
    }

    #[test]
    fn what_stripe_would_not_take_is_refused() {
        let mut b = with_lines(1);
        assert_eq!(page(&mut b, List::Lines, &[("payout", "po_2")]).0, 404);
        assert_eq!(page(&mut b, List::Lines, &[("payout", "po_1"), ("limit", "500")]).0, 400);
        assert_eq!(page(&mut b, List::Lines, &[("payout", "po_1"), ("starting_after", "txn_2_0")]).0, 400);
        assert_eq!(page(&mut b, List::Payouts, &[("page", "2")]).0, 400);
        let (_, all) = page(&mut b, List::Payouts, &[("status", "paid"), ("arrival_date[gte]", "0")]);
        assert_eq!((all["data"][0]["id"].as_str(), all["data"][0]["amount"].as_i64()), (Some("po_1"), Some(2)));
    }

    #[test]
    fn many_payouts_are_a_list_of_more_than_one_page() {
        let mut b = Bank::default();
        b.of_payouts(OfPayouts::Many { payouts: 130, amount: 900 }, Utc::now());
        let (_, first) = page(&mut b, List::Payouts, &[("limit", "100")]);
        let last = first["data"][99]["id"].as_str().unwrap().to_string();
        let (_, second) = page(&mut b, List::Payouts, &[("limit", "100"), ("starting_after", &last)]);
        assert_eq!((&first["has_more"], second["data"].as_array().unwrap().len(), &second["has_more"]), (&json!(true), 30, &json!(false)));
    }
}
