//! What an answer about a payment says to whoever sees the account of one member and does not work on bills: what happened,
//! and whether the money may be taken in another way now. The provider, its numbers and the bank's own words stay with billing.

use harbor_core::paying::{Cause, cause};
use uuid::Uuid;

use super::accounts::BillingAccount;
use super::failures::{self, Failure};
use super::pay_links;
use super::payments::{NOT_READ, Payment, PaymentRow};
use crate::auth::Caller;
use crate::moving_payments::history::OldPayment;

const NO_ANSWER: &str = "The bank has not answered yet. Do not take this payment again. Billing is looking at it.";
const ANOTHER_AMOUNT: &str = "Another amount was taken than was asked for. Do not take this payment again. Billing is looking at it.";
const MISSING: &str = "The money for this payment is still missing and can come later. Do not take it again. Billing is looking at it.";
const NOT_YET: &str = "The bank could not collect this payment yet, and still can. Do not take it again. Billing is looking at it.";
const DISPUTED: &str = "The payer's bank is looking into this payment. Do not take it again. Billing is looking at it.";
const BOTH_WAYS: &str =
    "This payment was refunded, and the payer's bank asks for it back or took it as well. Do not take or give back anything for it. Billing is looking at it.";
/// Said at the desk instead of taking money.
pub const HOLD: &str =
    "There is news about an earlier payment that somebody has to look at first. Take nothing for what they owe until then. Billing is looking at it.";
const NEWS: &str =
    "There is news about this payment that somebody has to look at first. Do not give anything back for it. Do not take it again. Billing is looking at it.";
const TAKEN_BACK: &str = "This payment was taken back. What they owe now stands on their account, and they can pay it another way.";
const NOT_TAKEN: &str = "This payment was not taken. What they owe now stands on their account, and they can pay it another way.";
const TAKEN: &str = "This payment was taken. Do not take it again. Billing is looking at it.";
const LET_GO: &str = "Nobody knows whether this was taken. They should look at their statement before they pay again.";
const NOT_SENT: &str = "It was not sent to the bank, so nothing was taken.";
const REFUND_FAILED: &str = "It did not reach the payer. Billing is looking at it.";
const REFUND_OPEN: &str = "Nobody knows yet whether it went out. Do not give it back again. Billing is looking at it.";

/// At which clubs somebody works on bills, and at which they see them. None is every club.
pub struct Sight {
    works: Option<Vec<Uuid>>,
    sees: Option<Vec<Uuid>>,
}

impl Sight {
    pub fn of(caller: &Caller) -> Self {
        Self { works: caller.clubs_or_none("billing.write"), sees: caller.clubs_or_none("billing.read") }
    }

    fn works(&self, club: Uuid) -> bool {
        self.works.as_ref().is_none_or(|at| at.contains(&club))
    }

    fn sees(&self, club: Uuid) -> bool {
        self.works(club) || self.sees.as_ref().is_none_or(|at| at.contains(&club))
    }

    pub fn row(&self, mut p: PaymentRow) -> PaymentRow {
        if !self.works(p.club_id) {
            p.look = p.look.is_some().then(|| warning(&p).into());
            (p.to_do, p.twice_minor) = (None, None);
        }
        if !self.sees(p.club_id) {
            p.decline_text = p.decline_text.is_some().then(|| refusal(&p).into());
            (p.provider, p.provider_ref, p.found_ref, p.in_short) = (None, None, None, None);
        }
        p
    }

    pub fn payment(&self, mut p: Payment) -> Payment {
        if !self.sees(p.row.club_id) {
            for r in &mut p.refunds {
                let said = if r.state == "failed" { REFUND_FAILED } else { REFUND_OPEN };
                r.failure = r.failure.is_some().then(|| said.into());
            }
            for d in &mut p.disputes {
                d.reason = None;
            }
        }
        p.row = self.row(p.row);
        p
    }

    pub fn failure(&self, mut f: Failure) -> Failure {
        if !self.sees(f.club_id) && f.code != failures::LET_GO {
            f.code.clone_from(&f.cause);
            f.said = None;
        }
        f
    }

    pub fn account(&self, mut a: BillingAccount) -> BillingAccount {
        if !self.sees(a.club_id) {
            a.provider = None;
            for m in &mut a.methods {
                m.provider = None;
            }
            if let Some(d) = &mut a.debt {
                let said = match d.last_state.as_deref() {
                    _ if d.news => HOLD,
                    Some("returned") => TAKEN_BACK,
                    _ if d.last_text.as_deref() == Some(pay_links::LET_GO) => LET_GO,
                    Some("missed") => NOT_SENT,
                    _ => plain(d.cause.as_deref().and_then(Cause::named).unwrap_or(Cause::Unknown)),
                };
                d.last_text = d.last_text.is_some().then(|| said.into());
            }
        }
        a
    }

    pub fn old(&self, club: Uuid, mut p: OldPayment) -> OldPayment {
        if !self.sees(club) {
            (p.provider, p.payment_ref) = (None, None);
        }
        p
    }
}

/// The more careful one comes first: whatever may still take money, or has taken it, is said before that they can pay again.
fn warning(p: &PaymentRow) -> &'static str {
    match p.state.as_str() {
        // What it says may be that the payment ended in another way than Harbor has it.
        _ if p.look.as_deref().is_some_and(|l| l.contains(NOT_READ)) => NEWS,
        _ if p.let_go => LET_GO,
        _ if p.missing_since.is_some() => MISSING,
        _ if p.collects_until.is_some() => NOT_YET,
        "unknown" if p.provider_ref.is_some() => ANOTHER_AMOUNT,
        "declined" | "missed" => NOT_TAKEN,
        "paid" if (p.taken_back || p.disputed) && p.refunded_minor > 0 => BOTH_WAYS,
        "paid" if p.disputed => DISPUTED,
        "paid" if p.taken_back => TAKEN_BACK,
        "paid" => TAKEN,
        _ => NO_ANSWER,
    }
}

fn refusal(p: &PaymentRow) -> &'static str {
    match p.state.as_str() {
        _ if p.let_go => LET_GO,
        "missed" => NOT_SENT,
        _ => why_not(&p.how, p.decline_code.as_deref()),
    }
}

/// Why a payment was declined, in the words of the desk.
pub fn why_not(how: &str, code: Option<&str>) -> &'static str {
    plain(code.map_or(Cause::Unknown, |code| cause(how, code)))
}

fn plain(why: Cause) -> &'static str {
    match why {
        Cause::Provider | Cause::BankAway => "The bank could not be reached.",
        Cause::NoMoney => "There was not enough money.",
        Cause::BankSaidNo | Cause::TooOften | Cause::SuspectedFraud => "The bank did not accept it.",
        Cause::Unknown => "It did not go through.",
        Cause::NeedsPayer => "The bank wants the payer to confirm it.",
        Cause::Expired => "The card has expired.",
        Cause::WrongDetails | Cause::Closed => "The card or bank account cannot be used any more.",
        Cause::Disputed => "The payer's bank is looking into an earlier payment.",
        Cause::NoPermission => "The bank says that the payer did not agree to it.",
    }
}
