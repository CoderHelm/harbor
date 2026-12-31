//! Every way to pay at the desk, in one place. A sale asks `take` for the money and `give_back`
//! for a refund, and posts what they answer to the ledger.

use sqlx::PgConnection;
use uuid::Uuid;

use crate::error::{Error, Result};

/// Money that is to change hands, inside the transaction of its sale.
pub struct Tender<'a> {
    pub sale: Uuid,
    pub club: Uuid,
    pub method: &'a str,
    pub amount_minor: i64,
    pub currency: &'a str,
    /// The check or the wire, as the clerk typed it.
    pub reference: Option<&'a str>,
    /// Who pays, for on account and credit.
    pub account: Option<Uuid>,
    /// The open drawer, for cash.
    pub drawer: Option<Uuid>,
    /// What went off a gift card for this, or back onto it.
    pub card_move: Option<Uuid>,
    /// On a return: the very check or wire they gave is handed back, since it had not gone to the bank.
    pub untouched: bool,
}

/// Where the money sits: one side of the ledger entry. The sale posts the other side.
#[derive(Debug, PartialEq)]
pub struct Posting {
    pub ledger_code: &'static str,
    pub account: Option<Uuid>,
}

/// Whether a desk can take money this way. Any other way is neither listed nor switched on.
pub fn known(method: &str) -> bool {
    matches!(method, "cash" | "check" | "wire" | "on_account" | "credit" | "gift_card")
}

/// Takes the money. An error undoes the whole sale, so a method that moves money outside the
/// database must be able to repeat its answer for the same `sale`.
pub async fn take(_tx: &mut PgConnection, t: &Tender<'_>) -> Result<Posting> {
    posting(t)
}

/// Gives money back the way it came, or refuses. A new check or wire is paid by the club's bank.
pub async fn give_back(_tx: &mut PgConnection, t: &Tender<'_>) -> Result<Posting> {
    let p = posting(t)?;
    Ok(if matches!(t.method, "check" | "wire") && !t.untouched { Posting { ledger_code: "bank", ..p } } else { p })
}

fn posting(t: &Tender<'_>) -> Result<Posting> {
    let missing = |field: &str, words: &str| Err(Error::invalid(field, words));
    match t.method {
        "cash" if t.drawer.is_none() => missing("drawer", "Open the drawer and count it first."),
        "cash" => Ok(Posting { ledger_code: "undeposited", account: None }),
        "check" | "wire" if t.reference.is_none() => {
            missing("reference", if t.method == "check" { "Write the check number." } else { "Write the bank's reference." })
        }
        "check" => Ok(Posting { ledger_code: "undeposited", account: None }),
        "wire" => Ok(Posting { ledger_code: "undeposited", account: None }),
        "on_account" if t.account.is_none() => missing("payer_id", "Choose whose account to charge."),
        "on_account" => Ok(Posting { ledger_code: "receivable", account: t.account }),
        "credit" if t.account.is_none() => missing("payer_id", "Choose whose credit to use."),
        "credit" => Ok(Posting { ledger_code: "credit", account: t.account }),
        "gift_card" if t.card_move.is_none() => missing("code", "Write the code of the gift card."),
        "gift_card" => Ok(Posting { ledger_code: "gift_cards", account: None }),
        _ => missing("method", "That is not a way to pay."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_method_says_what_it_needs() {
        let t = Tender {
            sale: Uuid::nil(),
            club: Uuid::nil(),
            method: "cash",
            amount_minor: 1,
            currency: "USD",
            reference: None,
            account: None,
            drawer: None,
            card_move: None,
            untouched: false,
        };
        assert!(posting(&t).is_err());
        assert_eq!(posting(&Tender { drawer: Some(Uuid::nil()), ..t }).unwrap().ledger_code, "undeposited");
        assert_eq!(posting(&Tender { method: "gift_card", card_move: Some(Uuid::nil()), ..t }).unwrap().ledger_code, "gift_cards");
        for method in ["check", "wire", "on_account", "card_terminal", "gift_card", "credit", "shells"] {
            let t = Tender {
                sale: Uuid::nil(),
                club: Uuid::nil(),
                method,
                amount_minor: 1,
                currency: "USD",
                reference: None,
                account: None,
                drawer: None,
                card_move: None,
                untouched: false,
            };
            assert!(posting(&t).is_err(), "{method}");
        }
    }
}
