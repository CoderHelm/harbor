//! What follows a payment that did not work or came back. Only the code decides, never the words
//! that came with it. A code nobody knows is never charged again without a person. How often
//! something may be tried again is counted in the database, in `billing.why_not`.

use serde::{Deserialize, Serialize};

/// Why a payment did not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// The provider or the club's account with it had a problem. The payer has nothing to do with it.
    Provider,
    BankAway,
    NoMoney,
    BankSaidNo,
    /// The provider stopped the charge, since the card was tried too often.
    TooOften,
    /// The bank wants the card holder to be there.
    NeedsPayer,
    /// No code, or one that is not known.
    Unknown,
    SuspectedFraud,
    Expired,
    WrongDetails,
    /// Closed, lost, stolen, frozen or not made for this.
    Closed,
    Disputed,
    /// The payer took back the permission, stopped the payment or says they never agreed.
    NoPermission,
}

/// What Harbor does about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Next {
    /// The steps of the debt may charge it again, within the limits.
    Again,
    /// The same as `again`, and it does not count against the payer.
    NobodysFault,
    /// This debt is paid with a link. The next bill may use the method again.
    Link,
    /// Nothing is charged to it for 30 days.
    Rest,
    /// Nothing is charged by itself until a person has looked.
    Person,
    /// This way to pay is not used again. The payer is asked for another.
    Another,
    /// Nobody charges it until the payer agrees again. A person is told.
    Stop,
}

/// What a member is told once a person allowed Harbor to charge them again, whatever stood in the way before.
pub const TOLD_AGAIN: &str = "A payment to us is still open. We will try to collect it again soon. You can also pay another way, or talk to us.";

/// What a member is told when no other try is planned, although the reason alone would allow one.
const NONE_PLANNED: &str = "Your payment did not go through, and it is still open. Please pay now or another way, or talk to us.";

impl Cause {
    /// What a member is told about a debt. It announces another try exactly when `will_try` says that one comes.
    pub fn told_of_debt(self, bank: bool, will_try: bool) -> &'static str {
        match (will_try, matches!(self.next(), Next::Again | Next::NobodysFault)) {
            (true, false) => TOLD_AGAIN,
            (false, true) => NONE_PLANNED,
            _ => self.told(bank),
        }
    }

    pub fn next(self) -> Next {
        match self {
            Self::Provider => Next::NobodysFault,
            Self::BankAway | Self::NoMoney | Self::BankSaidNo => Next::Again,
            Self::TooOften => Next::Rest,
            Self::NeedsPayer => Next::Link,
            Self::Unknown | Self::SuspectedFraud | Self::Disputed => Next::Person,
            Self::Expired | Self::WrongDetails | Self::Closed => Next::Another,
            Self::NoPermission => Next::Stop,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::BankAway => "bank_away",
            Self::NoMoney => "no_money",
            Self::BankSaidNo => "bank_said_no",
            Self::TooOften => "too_often",
            Self::NeedsPayer => "needs_payer",
            Self::Unknown => "unknown",
            Self::SuspectedFraud => "suspected_fraud",
            Self::Expired => "expired",
            Self::WrongDetails => "wrong_details",
            Self::Closed => "closed",
            Self::Disputed => "disputed",
            Self::NoPermission => "no_permission",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        ALL.iter().copied().find(|c| c.name() == name)
    }

    /// What a member is told. It never repeats the bank's words, and never says that a payment
    /// was turned down when it was taken back.
    pub fn told(self, bank: bool) -> &'static str {
        match self {
            Self::Provider => "We could not collect your payment because of a problem on our side. You do not have to do anything. We will try again.",
            Self::BankAway => "Your bank could not be reached, so your payment did not go through. We will try again in a few days.",
            Self::NoMoney if bank => "Your bank sent your payment back because there was not enough money in the account. We will try again in a few days.",
            Self::NoMoney | Self::BankSaidNo => {
                "Your bank did not accept your payment. We will try again in a few days. You can also pay now, or use another card."
            }
            Self::TooOften | Self::SuspectedFraud | Self::Unknown => {
                "Your payment did not go through. We will not try again by ourselves. Please pay another way, or talk to us."
            }
            Self::NeedsPayer => "Your bank wants you to confirm this payment yourself. Please use the link to pay.",
            Self::Expired => "Your card has expired. Please add a new one.",
            Self::WrongDetails if bank => "Your bank account could not be found with the details we have. Please add it again.",
            Self::WrongDetails | Self::Closed => {
                if bank {
                    "Your bank account can no longer be used for payments. Please add another way to pay."
                } else {
                    "Your card can no longer be used. Please add another way to pay."
                }
            }
            Self::Disputed => "Your bank is looking into a payment to us at your request. We will not charge this way to pay until that is settled.",
            Self::NoPermission => "Your bank tells us that you did not agree to a payment. We have stopped charging this way to pay. Please talk to us.",
        }
    }
}

const ALL: [Cause; 13] = [
    Cause::Provider,
    Cause::BankAway,
    Cause::NoMoney,
    Cause::BankSaidNo,
    Cause::TooOften,
    Cause::NeedsPayer,
    Cause::Unknown,
    Cause::SuspectedFraud,
    Cause::Expired,
    Cause::WrongDetails,
    Cause::Closed,
    Cause::Disputed,
    Cause::NoPermission,
];

/// Why a payment failed, by its code.
///
/// One reason can have several codes, set apart by spaces: the provider's own, then `raw:` with
/// what the bank said, `advice:` with what the card network advises, and `updater:` with what it
/// knows of the card. The strictest one counts.
/// A code that is not known counts only when there is no other.
pub fn cause(kind: &str, code: &str) -> Cause {
    let bank = kind == "bank";
    code.split_whitespace()
        .filter_map(|c| match c.split_once(':') {
            Some(("raw", c)) if bank => bank_return(c),
            Some(("raw", c)) => card_network(c),
            Some(("advice", c)) => advice(c),
            Some(("updater", c)) => updater(c),
            _ if bank => bank_return(c).or_else(|| provider_own(c)),
            _ => provider_own(c),
        })
        .max()
        .unwrap_or(Cause::Unknown)
}

/// Return codes of bank debits in the United States.
fn bank_return(code: &str) -> Option<Cause> {
    Some(match code {
        "R01" | "R09" => Cause::NoMoney,
        "R02" | "R12" | "R14" | "R15" | "R16" | "R20" | "R34" | "1063_101" => Cause::Closed,
        "R03" | "R04" | "R13" | "1063_201" => Cause::WrongDetails,
        "R05" | "R07" | "R08" | "R10" | "R11" | "R29" | "R51" => Cause::NoPermission,
        _ => return None,
    })
}

/// What the bank of a card answers.
fn card_network(code: &str) -> Option<Cause> {
    Some(match code {
        "01" | "03" | "05" | "10" | "62" | "78" | "93" => Cause::BankSaidNo,
        "51" | "61" | "65" | "N3" | "N4" => Cause::NoMoney,
        "06" | "19" | "86" | "91" | "96" => Cause::BankAway,
        "04" | "07" | "12" | "15" | "41" | "43" | "46" | "57" => Cause::Closed,
        "14" => Cause::WrongDetails,
        "54" => Cause::Expired,
        "34" | "59" | "63" => Cause::SuspectedFraud,
        "1A" | "55" | "70" | "75" | "82" | "N7" => Cause::NeedsPayer,
        "R0" | "R1" | "R3" => Cause::NoPermission,
        _ => return None,
    })
}

/// What a card network advises a club to do.
fn advice(code: &str) -> Option<Cause> {
    Some(match code {
        "01" => Cause::WrongDetails,
        "02" | "24" | "25" | "26" | "27" | "28" | "29" | "30" => Cause::NoMoney,
        "03" => Cause::Closed,
        "21" => Cause::NoPermission,
        "41" => Cause::NeedsPayer,
        "42" => Cause::SuspectedFraud,
        _ => return None,
    })
}

/// What a card network answered when it was asked for the card's new details.
fn updater(code: &str) -> Option<Cause> {
    match code {
        "CloseAccount" => Some(Cause::Closed),
        "ContactCardAccountHolder" => Some(Cause::WrongDetails),
        _ => None,
    }
}

/// Numbers are Adyen's reasons and words are Stripe's.
fn provider_own(code: &str) -> Option<Cause> {
    Some(match code {
        "4" | "21" | "provider" => Cause::Provider,
        "9" | "issuer_not_available" | "processing_error" | "reenter_transaction" => Cause::BankAway,
        "12" | "28" | "29" | "card_velocity_exceeded" | "insufficient_funds" | "withdrawal_count_limit_exceeded" => Cause::NoMoney,
        "2" | "3" | "27" | "call_issuer" | "do_not_honor" | "generic_decline" | "no_action_taken" | "try_again_later" => Cause::BankSaidNo,
        "46" => Cause::TooOften,
        "11" | "16" | "17" | "18" | "19" | "24" | "25" | "32" | "33" | "36" | "37" | "38" | "39" | "40" | "41" | "42" => Cause::NeedsPayer,
        "authentication_required" | "incorrect_cvc" | "invalid_cvc" | "offline_pin_required" | "online_or_offline_pin_required" | "restricted_card" => {
            Cause::NeedsPayer
        }
        "14" | "20" | "22" | "31" | "fraudulent" | "merchant_blacklist" | "security_violation" => Cause::SuspectedFraud,
        "6" | "expired_card" => Cause::Expired,
        "8" | "incorrect_number" | "invalid_account" | "invalid_account_number" | "invalid_number" | "no_account" => Cause::WrongDetails,
        "5" | "10" | "23" | "34" | "35" => Cause::Closed,
        "account_closed"
        | "bank_account_restricted"
        | "bank_ownership_changed"
        | "card_not_supported"
        | "do_not_try_again"
        | "lost_card"
        | "not_permitted"
        | "pickup_card"
        | "stolen_card"
        | "transaction_not_allowed" => Cause::Closed,
        "disputed" => Cause::Disputed,
        "26" | "50" | "debit_not_authorized" | "revocation_of_all_authorizations" | "revocation_of_authorization" | "stop_payment_order" => Cause::NoPermission,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(kind: &str, before: &str, codes: &str, cause_is: Cause, next: Next) {
        for code in codes.split(' ') {
            let code = format!("{before}{code}");
            assert_eq!((cause(kind, &code), cause(kind, &code).next()), (cause_is, next), "{kind} {code}");
        }
    }

    #[test]
    fn every_return_of_a_bank_debit_leads_to_one_thing() {
        all("bank", "", "R01 R09", Cause::NoMoney, Next::Again);
        all("bank", "", "R02 R12 R14 R15 R16 R20 R34 1063_101", Cause::Closed, Next::Another);
        all("bank", "", "R03 R04 R13 1063_201", Cause::WrongDetails, Next::Another);
        all("bank", "", "R05 R07 R08 R10 R11 R29 R51", Cause::NoPermission, Next::Stop);
        all("bank", "", "R06 R17 R31 R99 refused capture_failed", Cause::Unknown, Next::Person);
    }

    #[test]
    fn every_answer_about_a_card_leads_to_one_thing() {
        all("card", "raw:", "04 07 12 15 41 43 46 57", Cause::Closed, Next::Another);
        all("card", "raw:", "14", Cause::WrongDetails, Next::Another);
        all("card", "raw:", "R0 R1 R3", Cause::NoPermission, Next::Stop);
        all("card", "raw:", "51 61 65 N3 N4", Cause::NoMoney, Next::Again);
        all("card", "raw:", "01 03 05 62 78 93", Cause::BankSaidNo, Next::Again);
        all("card", "raw:", "19 86 91 96", Cause::BankAway, Next::Again);
        all("card", "raw:", "54", Cause::Expired, Next::Another);
        all("card", "raw:", "1A 55 70 75 82 N7", Cause::NeedsPayer, Next::Link);
        all("card", "raw:", "59 34 63", Cause::SuspectedFraud, Next::Person);
        all("card", "raw:", "ZZ 999", Cause::Unknown, Next::Person);
        all("card", "", "12 28 29 insufficient_funds", Cause::NoMoney, Next::Again);
        all("card", "", "5 10 23 34 35 lost_card stolen_card pickup_card", Cause::Closed, Next::Another);
        all("card", "", "26 50 stop_payment_order", Cause::NoPermission, Next::Stop);
        all("card", "", "11 38 authentication_required", Cause::NeedsPayer, Next::Link);
        all("card", "", "14 20 22 31 fraudulent", Cause::SuspectedFraud, Next::Person);
        all("card", "", "4 21", Cause::Provider, Next::NobodysFault);
        all("card", "", "7 15 refused terminal 77", Cause::Unknown, Next::Person);
    }

    #[test]
    fn the_same_number_means_different_things_to_a_bank_and_to_the_provider() {
        assert_eq!(cause("card", "46"), Cause::TooOften);
        assert_eq!(cause("card", "raw:46"), Cause::Closed);
        assert_eq!(cause("card", "raw:R1"), Cause::NoPermission);
        assert_eq!(cause("card", "R01"), Cause::Unknown);
    }

    #[test]
    fn the_strictest_of_several_codes_counts() {
        assert_eq!(cause("card", "2 raw:05"), Cause::BankSaidNo);
        assert_eq!(cause("card", "2 raw:43"), Cause::Closed);
        assert_eq!(cause("card", "12 raw:51 advice:21"), Cause::NoPermission);
        assert_eq!(cause("card", "2 raw:ZZ"), Cause::BankSaidNo);
        assert_eq!(cause("card", "2 updater:CloseAccount"), Cause::Closed);
        assert_eq!(cause("card", "2 updater:ContactCardAccountHolder"), Cause::WrongDetails);
        assert_eq!(cause("card", "2 updater:CardChanged"), Cause::BankSaidNo);
        assert_eq!(cause("card", ""), Cause::Unknown);
    }

    #[test]
    fn a_member_is_never_told_a_dispute_was_declined() {
        for c in ALL {
            assert_eq!(Cause::named(c.name()), Some(c));
            for bank in [true, false] {
                let said = c.told(bank);
                assert!(!said.is_empty() && !said.contains("declined") && !said.contains("refused"), "{said}");
            }
            assert_eq!(c.told(false).contains("We will try again"), matches!(c.next(), Next::Again | Next::NobodysFault), "{}", c.name());
            for (bank, will_try) in [(true, true), (true, false), (false, true), (false, false)] {
                let said = c.told_of_debt(bank, will_try);
                assert_eq!(said.contains("We will try"), will_try, "{}: {said}", c.name());
            }
        }
    }
}
