//! What a payer agrees to before a card or bank account is stored. The words are kept with every
//! agreement as they were shown, so a change here never changes what somebody agreed to before.

/// Changes with every change to the words.
pub const VERSION: &str = "2026-12-22";

/// The words for a payer of this club, for a `card` or a `bank` account.
pub fn words(kind: &str, club: &str) -> String {
    if kind == "bank" {
        format!(
            "I authorize {club} to debit the bank account I enter on the next page for what I owe {club}: my membership and what I add to it, on the day each payment is due, \
             for the amount on the bill I get. If a debit comes back because there was not enough money, {club} may send it again up to two times. {club} may also credit the account to \
             correct a mistake. This authorization stays in force until I end it by telling {club} in writing or in person, at least three business days before the next debit. \
             The account is mine, or I may sign for it."
        )
    } else {
        format!(
            "I authorize {club} to store the card I enter on the next page and to charge it for what I owe {club}: my membership and what I add to it, on the day each payment is due, \
             for the amount on the bill I get. This authorization stays in force until I end it by telling {club} in writing or in person. Payments that were due before that day are still owed."
        )
    }
}

/// What is agreed to for one bill of a place in a program, in full words.
pub struct Place<'a> {
    pub club: &'a str,
    /// Such as `180.00 USD`.
    pub total: &'a str,
    /// What is left to pay after account credit. None when nothing is.
    pub left: Option<&'a str>,
    /// Such as `January 15, 2027`.
    pub due_on: &'a str,
    /// The payer gets invoices, so nothing is charged to them automatically.
    pub by_invoice: bool,
    /// What is on file now, such as `Visa ending in 4242`.
    pub method: Option<&'a str>,
}

impl Place<'_> {
    fn now(&self) -> String {
        self.method.map(|m| format!(", now {m}")).unwrap_or_default()
    }

    /// What staff read to the payer. None when nothing is charged automatically.
    pub fn asked_at_the_desk(&self) -> Option<String> {
        let left = self.left.filter(|_| !self.by_invoice)?;
        Some(format!(
            "The payer agrees to pay {left} by {}. If it is not paid, Harbor can charge it to the payment method the payer has on file at that time{}. If a payment fails, it is tried again as \
             the club's rules for unpaid bills say. If the payment method changes, the amount and the day stay as agreed.",
            self.due_on,
            self.now()
        ))
    }

    /// What a member agrees to on their own page. The page shows these words and no others next to the box they tick.
    pub fn said_by_the_payer(&self) -> String {
        match self.left {
            None => format!("I agree that {} is paid from my account credit.", self.total),
            Some(left) if self.by_invoice => format!("I agree to pay {left} by {}.", self.due_on),
            Some(left) => format!(
                "I agree to pay {left} by {}. If it is not paid, {} can charge it to the payment method I have on file at that time{}. If a payment fails, it is tried again as the club's \
                 rules for unpaid bills say. If my payment method changes, the amount and the day stay as agreed.",
                self.due_on,
                self.club,
                self.now()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Place, words};

    #[test]
    fn a_place_says_the_amount_the_day_and_what_can_be_charged() {
        let p = Place {
            club: "Tidewater",
            total: "200.00 USD",
            left: Some("180.00 USD"),
            due_on: "January 15, 2027",
            by_invoice: false,
            method: Some("Visa ending in 4242"),
        };
        for said in [p.asked_at_the_desk().unwrap(), p.said_by_the_payer()] {
            for part in ["180.00 USD by January 15, 2027", "on file at that time, now Visa ending in 4242.", "tried again", "stay as agreed"] {
                assert!(said.contains(part) && !said.contains("  "), "{said}");
            }
        }
        assert!(p.said_by_the_payer().starts_with("I agree to pay") && p.said_by_the_payer().contains("Tidewater can charge it"));
        let sent = Place { by_invoice: true, ..p };
        assert_eq!((sent.asked_at_the_desk(), sent.said_by_the_payer().as_str()), (None, "I agree to pay 180.00 USD by January 15, 2027."));
        let paid = Place { left: None, ..sent };
        assert_eq!((paid.asked_at_the_desk(), paid.said_by_the_payer().as_str()), (None, "I agree that 200.00 USD is paid from my account credit."));
    }

    #[test]
    fn a_debit_is_agreed_to_with_everything_that_has_to_be_said() {
        let bank = words("bank", "Tidewater");
        for part in ["I authorize Tidewater to debit", "up to two times", "until I end it", "three business days", "I may sign for it"] {
            assert!(bank.contains(part), "{part}");
        }
        assert!(!bank.contains("  "));
        assert!(words("card", "Tidewater").contains("store the card"));
    }
}
