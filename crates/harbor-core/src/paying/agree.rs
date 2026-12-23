//! What a payer agrees to before a card or bank account is stored. The words are kept with every
//! agreement as they were shown, so a change here never changes what somebody agreed to before.

use chrono::NaiveDate;

use crate::membership::Cadence;
use crate::money;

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

/// Changes with every change to the words of [`After`].
pub const AFTER_VERSION: &str = "2026-12-24";

/// How a club gets what is due after the first bill.
pub enum Collects<'a> {
    /// The payer pays each bill, since nothing is stored to charge.
    Nothing,
    /// The club keeps the card that the first bill is paid with, and charges that.
    Kept,
    /// The club charges what the payer has stored, by its label.
    Stored(&'a str),
    Invoice,
}

/// What somebody agrees to who buys a membership online: what comes after the first bill.
pub struct After<'a> {
    pub club: &'a str,
    pub starts_on: NaiveDate,
    /// The first day after the first bill.
    pub on: NaiveDate,
    /// With tax.
    pub amount_minor: i64,
    pub currency: &'a str,
    pub cadence: Cadence,
    pub collects: Collects<'a>,
    /// What the first bill is paid with: `card` or `bank`.
    pub kind: &'a str,
    pub notice_days: i32,
    pub commitment_ends_on: Option<NaiveDate>,
}

impl After<'_> {
    pub fn words(&self) -> String {
        let club = self.club;
        let day = |d: NaiveDate| d.format("%b %-d, %Y").to_string();
        let amount = format!("{} {}", money::said(self.amount_minor, self.currency), if self.cadence == Cadence::Yearly { "a year" } else { "a month" });
        let what = if self.kind == "bank" { "bank account" } else { "card" };
        let (who, then) = match self.collects {
            Collects::Nothing => (
                format!("you pay {amount}"),
                format!(" The {what} you pay with now is not kept, and {club} does not charge it again. You pay each bill on the club's site or at the club."),
            ),
            Collects::Kept => (
                format!("{club} charges the {what} you pay with now {amount}"),
                format!(
                    " The payment provider stores the {what} for that. {club} also charges it for what you add to your membership, on the day it is due. \
                     You can end this by telling {club}. What was due before is still owed."
                ),
            ),
            Collects::Stored(label) => (format!("{club} charges your {label} {amount}"), format!(" The {what} you pay with now is not kept.")),
            Collects::Invoice => (format!("{club} sends you an invoice for {amount}"), format!(" The {what} you pay with now is not kept.")),
        };
        let leave = match self.notice_days {
            ..=0 => "You can leave on any day.".to_string(),
            1 => format!("To leave, tell {club} 1 day before."),
            n => format!("To leave, tell {club} {n} days before."),
        };
        let stays = self.commitment_ends_on.map(|d| format!(" You stay until {} at least.", day(d))).unwrap_or_default();
        let late = if self.kind == "bank" {
            format!(
                " A payment from a bank account takes some days, and your membership begins when it has arrived. If that is after {}, it begins on the day the payment arrives and is billed from then.",
                day(self.starts_on)
            )
        } else {
            String::new()
        };
        format!("From {} {who}, until you leave.{then} {leave}{stays}{late}", day(self.on))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{After, Collects, words};
    use crate::membership::Cadence;

    #[test]
    fn whoever_buys_reads_what_comes_after_and_how_the_club_gets_it() {
        let first = "2027-01-01".parse().unwrap();
        let after = |collects, notice_days| After {
            club: "Tidewater",
            starts_on: "2026-12-24".parse().unwrap(),
            on: first,
            amount_minor: 13_997,
            currency: "USD",
            cadence: Cadence::Monthly,
            collects,
            kind: "card",
            notice_days,
            commitment_ends_on: None,
        };
        assert_eq!(
            after(Collects::Nothing, 30).words(),
            "From Jan 1, 2027 you pay $139.97 a month, until you leave. The card you pay with now is not kept, and Tidewater does not charge it again. \
             You pay each bill on the club's site or at the club. To leave, tell Tidewater 30 days before."
        );
        assert_eq!(
            after(Collects::Kept, 30).words(),
            "From Jan 1, 2027 Tidewater charges the card you pay with now $139.97 a month, until you leave. The payment provider stores the card for that. \
             Tidewater also charges it for what you add to your membership, on the day it is due. You can end this by telling Tidewater. What was due before is still owed. \
             To leave, tell Tidewater 30 days before."
        );
        assert_eq!(
            after(Collects::Stored("Visa ending 4242"), 0).words(),
            "From Jan 1, 2027 Tidewater charges your Visa ending 4242 $139.97 a month, until you leave. The card you pay with now is not kept. You can leave on any day."
        );
        let yearly = After { cadence: Cadence::Yearly, amount_minor: 120_000, kind: "bank", commitment_ends_on: Some(first), ..after(Collects::Invoice, 1) };
        assert_eq!(
            yearly.words(),
            "From Jan 1, 2027 Tidewater sends you an invoice for $1,200.00 a year, until you leave. The bank account you pay with now is not kept. \
             To leave, tell Tidewater 1 day before. You stay until Jan 1, 2027 at least. A payment from a bank account takes some days, and your membership begins when it has arrived. \
             If that is after Dec 24, 2026, it begins on the day the payment arrives and is billed from then."
        );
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
