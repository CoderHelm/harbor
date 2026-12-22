//! What must hold, whatever happened. The provider's book is believed, and Harbor's is not.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};

use crate::bank::{Back, Book, Charge, State};
use crate::page::PAGE;

/// A payer, as the story and the desk know them, with what Harbor says next to it.
#[derive(Clone, Debug, Default)]
pub struct Payer {
    pub name: String,
    /// The names the provider knows them by. More than one after two records became one.
    pub shoppers: Vec<String>,
    /// Everything they agreed to pay so far, gift cards included.
    pub owed: i64,
    /// The part of it that is for gift cards.
    pub gifts_bought: i64,
    /// What the club took off their bills.
    pub forgiven: i64,
    /// Credit the club gave as a present.
    pub goodwill: i64,
    /// Cash and checks.
    pub hand_in: i64,
    pub hand_out: i64,
    /// What they paid with gift cards.
    pub gifts_used: i64,
    /// What anybody spent from the gift cards they bought.
    pub gifts_spent: i64,
    pub harbor_owes: i64,
    /// What is listed as open elsewhere: days nobody is known to have billed, or a debt in another system that still collects it.
    pub open_elsewhere: i64,
    /// What the days are worth that the check of a run lists as not billed.
    pub not_billed: i64,
    /// What the provider holds back in disputes, or could not collect yet, that Harbor shows as open. It is neither owed nor paid until they end.
    pub disputed: i64,
    /// What another system took after it was no longer allowed to. Harbor cannot prevent it, and has to show it.
    pub taken_wrongly: i64,
    /// The part of it that they paid themselves, on a page that Harbor had closed or on two at once.
    pub paid_late: i64,
    /// The lists on which a person sees today that this payer paid twice.
    pub double_on: Vec<String>,
    pub harbor_credit: i64,
    /// Why Harbor shows them to somebody, in every list a person works through.
    pub listed: Vec<String>,
}

/// A card or bank payment in Harbor's book.
#[derive(Clone, Debug, Default)]
pub struct Paid {
    pub id: String,
    pub state: String,
    pub taken: Option<i64>,
    pub currency: String,
    pub psp: Option<String>,
    /// Harbor asks somebody to look at it.
    pub look: bool,
    /// The credit the payer had when it was asked for.
    pub credit_before: i64,
    /// Harbor asked for it without anybody pressing a button.
    pub by_itself: bool,
}

/// A bill that was due when nothing had happened for some days, and is not paid.
#[derive(Clone, Debug)]
pub struct Unpaid {
    pub payer: String,
    pub bill: String,
    pub open: i64,
    pub due_on: NaiveDate,
    /// The provider was asked for it at least once.
    pub tried: bool,
    /// Why somebody is shown its payer.
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct GivenBack {
    pub id: String,
    pub state: String,
    pub amount: i64,
}

/// A charge of a run, with what the preview showed for it.
#[derive(Clone, Debug)]
pub struct Shown {
    pub payment: String,
    pub amount: i64,
    pub currency: String,
    /// The stored method, or none when the preview said there was no way to pay.
    pub token: Option<String>,
}

/// Somebody, or one of their methods, that may not be charged from some moment on.
#[derive(Clone, Debug)]
pub struct Bar {
    pub shopper: String,
    pub token: Option<String>,
    pub from: DateTime<Utc>,
    /// Empty while it lasts.
    pub until: Option<DateTime<Utc>>,
    /// The key it is about, when only one system may not.
    pub asked_by: Option<String>,
    pub why: String,
}

/// A line of a payout as Harbor has it.
#[derive(Clone, Debug)]
pub struct PaidOut {
    pub provider_ref: String,
    pub amount: i64,
    pub fee: i64,
    /// Why Harbor asks somebody about it.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Books {
    pub paid_out: Vec<PaidOut>,
    pub provider: Book,
    /// The key Harbor asks with. Other charges belong to another system.
    pub harbor_key: String,
    pub payers: Vec<Payer>,
    pub payments: Vec<Paid>,
    pub refunds: Vec<GivenBack>,
    pub shown: Vec<Shown>,
    pub bars: Vec<Bar>,
    pub unpaid: Vec<Unpaid>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Broken {
    pub rule: u8,
    pub what: String,
}

fn money(minor: i64) -> String {
    format!("{}{}.{:02}", if minor < 0 { "-" } else { "" }, minor.abs() / 100, minor.abs() % 100)
}

impl Books {
    fn taken(&self, p: &Payer) -> i64 {
        self.provider.charges.iter().filter(|c| p.shoppers.contains(&c.shopper) && c.state == State::Taken).map(|c| c.amount).sum()
    }

    /// What went back to a payer through the provider: refunds that arrived and money the bank took back.
    fn returned(&self, p: &Payer) -> i64 {
        let whose: HashMap<&str, &String> = self.provider.charges.iter().map(|c| (c.psp.as_str(), &c.shopper)).collect();
        let theirs = |payment: &str| whose.get(payment).is_some_and(|s| p.shoppers.contains(s));
        self.provider.refunds.iter().filter(|r| r.state == Back::Given && theirs(&r.payment)).map(|r| r.amount).sum::<i64>()
            + self.provider.disputes.iter().filter(|d| d.withdrawn && theirs(&d.payment)).map(|d| d.amount).sum::<i64>()
    }

    /// What was authorised, and the provider could not collect so far.
    fn not_collected(&self, p: &Payer) -> i64 {
        self.provider.charges.iter().filter(|c| p.shoppers.contains(&c.shopper) && c.state == State::CaptureFailed).map(|c| c.amount).sum()
    }

    pub fn broken(&self) -> Vec<Broken> {
        let mut out = Vec::new();
        let mut say = |rule, what: String| out.push(Broken { rule, what });
        for p in &self.payers {
            let (taken, returned) = (self.taken(p), self.returned(p));
            let paid = taken - returned + p.hand_in - p.hand_out + p.gifts_used;
            let theirs = p.taken_wrongly > 0 && paid - p.owed <= p.taken_wrongly;
            if paid > p.owed && theirs && p.double_on.is_empty() {
                say(
                    1,
                    format!(
                        "{} paid {} and owed {}, because another system took {} as well, and no list says so today. They are on {:?}",
                        p.name,
                        money(paid),
                        money(p.owed),
                        money(p.taken_wrongly),
                        p.listed
                    ),
                );
            } else if paid > p.owed && !theirs {
                say(1, format!("{} paid {} and owed {}", p.name, money(paid), money(p.owed)));
            }
            let disputed = p.disputed.min(returned + self.not_collected(p));
            let short = p.owed - p.forgiven - p.goodwill - paid;
            if short > 0 && (p.listed.is_empty() || (p.harbor_owes + p.not_billed).max(p.open_elsewhere) + disputed < short) {
                say(2, format!("{} has not paid {}. Harbor says they owe {}, and lists them for {:?}", p.name, money(short), money(p.harbor_owes), p.listed));
            }
            let back = returned + p.hand_out + p.harbor_credit + p.gifts_spent;
            let kept = (p.owed - p.gifts_bought - p.forgiven - p.harbor_owes - disputed).max(0);
            let came = taken + p.hand_in + p.goodwill + p.gifts_used;
            if back > 0 && back + kept > came {
                say(4, format!("{} got back or can spend {}, and keeps {} of membership, for {} that came in", p.name, money(back), money(kept), money(came)));
            }
        }
        for s in &self.shown {
            let Some(c) = self.provider.charges.iter().find(|c| c.reference == s.payment) else { continue };
            if (c.amount, &c.currency, Some(&c.token)) != (s.amount, &s.currency, s.token.as_ref()) {
                say(
                    3,
                    format!(
                        "{} was charged {} {} on {}, and the preview showed {} {} on {:?}",
                        c.shopper,
                        money(c.amount),
                        c.currency,
                        c.token,
                        money(s.amount),
                        s.currency,
                        s.token
                    ),
                );
            }
        }
        for p in self.payments.iter().filter(|p| p.credit_before > 0) {
            if self.provider.charges.iter().any(|c| c.reference == p.id) {
                say(4, format!("payment {} was asked for while the payer had {} of credit", p.id, money(p.credit_before)));
            }
        }
        for b in &self.bars {
            let within = |c: &&Charge| c.at > b.from && b.until.is_none_or(|u| c.at < u);
            let about = |c: &&Charge| b.token.as_ref().is_none_or(|t| *t == c.token) && b.asked_by.as_ref().is_none_or(|k| *k == c.asked_by);
            for c in self.provider.charges.iter().filter(|c| c.shopper == b.shopper).filter(within).filter(about) {
                say(5, format!("{} was asked for {} on {} after this: {}", c.shopper, money(c.amount), c.token, b.why));
            }
        }
        for u in self.unpaid.iter().filter(|u| !u.tried && u.reasons.is_empty()) {
            say(2, format!("{} of the bill {} of {} was due on {}, was never asked for, and no list says why", money(u.open), u.bill, u.payer, u.due_on));
        }
        let mut tries: HashMap<(&str, &str, NaiveDate), usize> = HashMap::new();
        for c in self.provider.charges.iter().filter(|c| self.payments.iter().any(|p| p.by_itself && p.id == c.reference)) {
            *tries.entry((&c.shopper, &c.token, c.at.date_naive())).or_default() += 1;
        }
        for ((shopper, token, day), times) in tries.into_iter().filter(|(_, times)| *times > 1) {
            say(5, format!("{shopper} was charged {times} times on {token} on {day} without anybody asking for it"));
        }
        self.same_books(&mut say);
        for m in &self.provider.misuse {
            say(1, m.clone());
        }
        out
    }

    /// Harbor's book against the provider's. A difference is fine only while Harbor shows it.
    fn same_books(&self, say: &mut impl FnMut(u8, String)) {
        let known: HashMap<&str, &Paid> = self.payments.iter().map(|p| (p.id.as_str(), p)).collect();
        let ours: Vec<&Charge> = self.provider.charges.iter().filter(|c| c.asked_by == self.harbor_key).collect();
        for c in &ours {
            // The page of a payment asks for another card after a no, so only the payment itself is Harbor's business.
            if c.token == PAGE && c.state == State::Refused {
                continue;
            }
            // Two payments on one page have one reference.
            let by_psp = self.payments.iter().find(|p| p.psp.as_deref() == Some(&c.psp));
            let Some(p) = by_psp.or_else(|| known.get(c.reference.as_str()).copied()) else {
                say(6, format!("the provider has a charge {} of {} that Harbor does not know", c.psp, money(c.amount)));
                continue;
            };
            let same = match c.state {
                State::Taken => p.state == "paid" && p.taken == Some(c.amount) && p.currency == c.currency && p.psp.as_deref() == Some(&c.psp),
                State::Pending => p.state == "pending",
                State::Refused | State::Cancelled | State::CaptureFailed => matches!(p.state.as_str(), "declined" | "missed"),
            };
            let shown = p.look || matches!(p.state.as_str(), "sent" | "unknown" | "pending");
            if !same && !shown {
                say(6, format!("the provider says {:?} {} for {}, and Harbor says {} {:?}", c.state, money(c.amount), p.id, p.state, p.taken));
            }
        }
        for p in self.payments.iter().filter(|p| p.state == "paid") {
            if !ours.iter().any(|c| c.reference == p.id || Some(&c.psp) == p.psp.as_ref()) {
                say(6, format!("Harbor says {} was paid, and the provider never heard of it", p.id));
            }
        }
        for m in self.provider.moves.iter().filter(|m| m.batch.is_some()) {
            // A payment can come in, go back and come in again, so all of one payment with one amount count together.
            let same: Vec<_> = self.provider.moves.iter().filter(|o| o.batch.is_some() && o.psp == m.psp && o.amount == m.amount).collect();
            let named = |l: &PaidOut| l.provider_ref == m.psp || same.iter().any(|o| !o.by.is_empty() && l.provider_ref == o.by);
            let lines: Vec<&PaidOut> = self.paid_out.iter().filter(|l| l.amount == m.amount && named(l)).collect();
            if lines.len() != same.len() {
                say(6, format!("{} {} of {} was paid out {} times, and Harbor has it {} times", m.kind, m.psp, money(m.amount), same.len(), lines.len()));
                continue;
            }
            let (fee, theirs): (i64, i64) = (same.iter().map(|o| o.fee).sum(), lines.iter().map(|l| l.fee).sum());
            if fee != theirs {
                say(6, format!("the fee for {} was {}, and Harbor says {}", m.psp, money(fee), money(theirs)));
            }
            let plain = m.kind == "Settled" && self.payments.iter().any(|p| p.psp.as_ref() == Some(&m.psp) && p.state == "paid" && p.taken == Some(m.amount));
            if let (true, Some(why)) = (plain, lines.iter().find_map(|l| l.problem.as_ref())) {
                say(6, format!("Harbor cannot place its own payment {} in a payout: {why}", m.psp));
            }
        }
        for r in &self.provider.refunds {
            let known = self.refunds.iter().find(|h| h.id == r.reference);
            let same = known.is_some_and(|h| {
                h.amount == r.amount
                    && match r.state {
                        Back::Given => matches!(h.state.as_str(), "done" | "sent" | "unknown"),
                        Back::Asked => matches!(h.state.as_str(), "sent" | "unknown"),
                        Back::Refused | Back::Returned => h.state == "failed",
                    }
            });
            if !same {
                say(6, format!("the provider says a refund of {} is {:?}, and Harbor says {:?}", money(r.amount), r.state, known.map(|h| &h.state)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn charge(n: usize, amount: i64) -> Charge {
        Charge {
            psp: format!("PSP{n}"),
            merchant: "Shop".into(),
            reference: format!("pay{n}"),
            shopper: "S1".into(),
            token: "T1".into(),
            amount,
            currency: "USD".into(),
            method: "visa".into(),
            state: State::Taken,
            asked_by: "harbor".into(),
            at: Utc::now(),
        }
    }

    fn paid(n: usize, amount: i64) -> Paid {
        Paid { id: format!("pay{n}"), state: "paid".into(), taken: Some(amount), currency: "USD".into(), psp: Some(format!("PSP{n}")), ..Paid::default() }
    }

    /// One member who owed a month and paid it.
    fn good() -> Books {
        Books {
            provider: Book { charges: vec![charge(1, 12_900)], ..Book::default() },
            harbor_key: "harbor".into(),
            payers: vec![Payer { name: "Ada".into(), shoppers: vec!["S1".into()], owed: 12_900, ..Payer::default() }],
            payments: vec![paid(1, 12_900)],
            shown: vec![Shown { payment: "pay1".into(), amount: 12_900, currency: "USD".into(), token: Some("T1".into()) }],
            ..Books::default()
        }
    }

    fn rules(b: &Books) -> Vec<u8> {
        let mut rules: Vec<u8> = b.broken().iter().map(|b| b.rule).collect();
        rules.dedup();
        rules
    }

    fn refund(state: Back) -> crate::bank::Refund {
        crate::bank::Refund { psp: "R1".into(), payment: "PSP1".into(), reference: "ref1".into(), amount: 12_900, state, at: Utc::now() }
    }

    #[test]
    fn a_month_paid_once_is_right() {
        assert_eq!(good().broken(), []);
    }

    #[test]
    fn a_second_charge_or_cash_for_the_same_month_is_found() {
        let mut b = good();
        b.provider.charges.push(charge(2, 12_900));
        b.payments.push(paid(2, 12_900));
        assert_eq!(rules(&b), [1]);
        let mut b = good();
        b.payers[0].hand_in = 12_900;
        assert_eq!(rules(&b), [1]);
        // Also when another system made it.
        let mut b = good();
        b.provider.charges.push(Charge { asked_by: "old".into(), ..charge(2, 12_900) });
        assert_eq!(rules(&b), [1]);
    }

    #[test]
    fn a_bill_nobody_ever_asked_for_needs_a_reason() {
        let mut b = good();
        let bill = |tried, reasons| Unpaid { payer: "Ada".into(), bill: "B1".into(), open: 100, due_on: Utc::now().date_naive(), tried, reasons };
        b.unpaid = vec![bill(true, vec![]), bill(false, vec!["debts".into()])];
        assert_eq!(b.broken(), []);
        b.unpaid.push(bill(false, vec![]));
        assert_eq!(rules(&b), [2]);
    }

    #[test]
    fn a_card_is_tried_once_a_day_unless_somebody_presses() {
        let mut b = good();
        b.payers[0].owed = 25_800;
        b.provider.charges.push(charge(2, 12_900));
        b.payments.push(paid(2, 12_900));
        b.payments[0].by_itself = true;
        assert_eq!(b.broken(), []);
        b.payments[1].by_itself = true;
        assert_eq!(rules(&b), [5]);
        b.provider.charges[1].at += chrono::TimeDelta::days(1);
        assert_eq!(b.broken(), []);
    }

    #[test]
    fn what_another_system_took_wrongly_has_to_be_on_a_list() {
        let mut b = good();
        b.provider.charges.push(Charge { asked_by: "old".into(), ..charge(2, 12_900) });
        b.payers[0].taken_wrongly = 12_900;
        b.payers[0].listed = vec!["a bill that is not late".into()];
        assert_eq!(rules(&b), [1], "a list about something else");
        b.payers[0].double_on = vec!["the check of a run".into()];
        assert_eq!(b.broken(), []);
        b.payers[0].hand_in = 100;
        assert_eq!(rules(&b), [1], "more is too much than that system took");
    }

    #[test]
    fn a_month_nobody_paid_has_to_be_on_a_list_for_all_of_it() {
        let mut b = good();
        b.payers[0].owed = 25_800;
        assert_eq!(rules(&b), [2]);
        b.payers[0].harbor_owes = 12_900;
        assert_eq!(rules(&b), [2], "a debt nobody is shown");
        b.payers[0].listed = vec!["debts".into()];
        assert_eq!(b.broken(), []);
        b.payers[0].harbor_owes = 10_000;
        assert_eq!(rules(&b), [2], "a list with too little on it");
    }

    #[test]
    fn money_in_a_dispute_has_to_be_shown_and_is_not_owed_yet() {
        let mut b = good();
        b.provider.disputes.push(crate::bank::Dispute { psp: "D1".into(), payment: "PSP1".into(), amount: 12_900, withdrawn: true, at: Utc::now() });
        assert_eq!(rules(&b), [2, 4]);
        b.payers[0].disputed = 12_900;
        assert_eq!(rules(&b), [2], "an open dispute nobody is shown");
        b.payers[0].listed = vec!["a payment in dispute".into()];
        assert_eq!(b.broken(), []);
        b.payers[0].disputed = 10_000;
        assert_eq!(rules(&b), [2, 4], "a dispute with too little in it");
    }

    #[test]
    fn a_charge_the_preview_did_not_show_is_found() {
        for change in [
            |s: &mut Shown| s.amount = 12_800,
            |s: &mut Shown| s.currency = "CAD".into(),
            |s: &mut Shown| s.token = Some("T2".into()),
            |s: &mut Shown| s.token = None,
        ] {
            let mut b = good();
            change(&mut b.shown[0]);
            assert_eq!(rules(&b), [3]);
        }
    }

    #[test]
    fn money_given_back_twice_is_found() {
        let mut b = good();
        b.provider.refunds.push(refund(Back::Given));
        b.refunds.push(GivenBack { id: "ref1".into(), state: "done".into(), amount: 12_900 });
        b.payers[0].forgiven = 12_900;
        assert_eq!(b.broken(), []);
        b.payers[0].harbor_credit = 12_900;
        assert_eq!(rules(&b), [4], "refunded and credited");
        b.payers[0].harbor_credit = 0;
        b.payers[0].gifts_spent = 5_000;
        assert_eq!(rules(&b), [4], "refunded and spent");
    }

    #[test]
    fn a_charge_while_there_was_credit_is_found() {
        let mut b = good();
        b.payments[0].credit_before = 100;
        assert_eq!(rules(&b), [4]);
    }

    #[test]
    fn a_charge_that_was_not_allowed_is_found_and_an_earlier_one_is_not() {
        let mut b = good();
        let at = b.provider.charges[0].at;
        b.bars.push(Bar {
            shopper: "S1".into(),
            token: Some("T1".into()),
            from: at - chrono::TimeDelta::hours(1),
            until: None,
            asked_by: None,
            why: "a dispute".into(),
        });
        assert_eq!(rules(&b), [5]);
        b.bars[0].from = at;
        assert_eq!(b.broken(), []);
        b.bars[0] = Bar { token: Some("T2".into()), from: at - chrono::TimeDelta::hours(1), ..b.bars[0].clone() };
        assert_eq!(b.broken(), [], "another of their cards");
        let whole = Bar { token: None, asked_by: Some("harbor".into()), ..b.bars[0].clone() };
        b.bars[0] = whole.clone();
        assert_eq!(rules(&b), [5], "while another system owns them");
        b.bars[0] = Bar { until: Some(at), ..whole.clone() };
        assert_eq!(b.broken(), [], "after they were handed over");
        b.bars[0] = Bar { asked_by: Some("old".into()), ..whole };
        assert_eq!(b.broken(), [], "it is the other system that may not");
    }

    #[test]
    fn a_payout_that_harbor_has_differently_is_found() {
        let mut b = good();
        let at = b.provider.charges[0].at;
        b.provider.moves.push(crate::bank::Move { psp: "PSP1".into(), by: String::new(), kind: "Settled".into(), amount: 12_900, fee: 30, at, batch: Some(1) });
        assert_eq!(rules(&b), [6], "Harbor does not have it");
        b.paid_out.push(PaidOut { provider_ref: "PSP1".into(), amount: 12_900, fee: 30, problem: None });
        assert_eq!(b.broken(), []);
        b.paid_out[0].problem = Some("unknown".into());
        assert_eq!(rules(&b), [6], "it does not know its own payment");
        b.paid_out[0] = PaidOut { fee: 0, problem: None, ..b.paid_out[0].clone() };
        assert_eq!(rules(&b), [6], "another fee");
        b.paid_out = vec![PaidOut { fee: 30, ..b.paid_out[0].clone() }; 2];
        assert_eq!(rules(&b), [6], "it has it twice");
        // A dispute was won, so the same amount came in twice, and once under a number of its own.
        let won = crate::bank::Move { by: "DIS1".into(), kind: "ChargebackReversed".into(), fee: 0, ..b.provider.moves[0].clone() };
        b.provider.moves.push(won);
        b.paid_out[1] = PaidOut { provider_ref: "DIS1".into(), fee: 0, ..b.paid_out[0].clone() };
        assert_eq!(b.broken(), []);
    }

    #[test]
    fn a_difference_between_the_books_is_found_unless_harbor_shows_it() {
        let mut b = good();
        b.payments[0] = Paid { state: "missed".into(), taken: None, psp: None, ..b.payments[0].clone() };
        assert_eq!(rules(&b), [6]);
        b.payments[0].look = true;
        assert_eq!(b.broken(), []);
        let mut b = good();
        b.provider.charges[0].state = State::CaptureFailed;
        assert_eq!(rules(&b), [2, 6]);
        b.payments[0].look = true;
        assert_eq!(rules(&b), [2], "a payment to look at, and nothing says what is missing");
        b.payers[0].disputed = 12_900;
        b.payers[0].listed = vec!["a payment in dispute".into()];
        assert_eq!(b.broken(), []);
        let mut b = good();
        b.payments.clear();
        assert_eq!(rules(&b), [6], "unknown to Harbor");
        let mut b = good();
        b.provider.refunds.push(refund(Back::Returned));
        b.refunds.push(GivenBack { id: "ref1".into(), state: "done".into(), amount: 12_900 });
        assert_eq!(rules(&b), [6], "a refund that came back");
    }
}
