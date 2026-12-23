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

#[cfg(test)]
mod tests {
    use super::words;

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
