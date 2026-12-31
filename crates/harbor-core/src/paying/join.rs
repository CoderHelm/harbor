//! Joining a file from the payment provider to the people Harbor knows. Used for the output of
//! moving cards between processors, and for a report that names the payer's reference.

use std::collections::{HashMap, HashSet};

use chrono::{Months, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::check::holds_card_number;

/// One row of the provider's file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub line: u64,
    /// False when the provider says it was not brought in.
    pub stored: bool,
    pub payer_ref: String,
    pub token: String,
    /// What was sent along to find the row again.
    pub echo: String,
    pub account: String,
    pub last_four: Option<String>,
    pub brand: String,
    pub expires_on: Option<NaiveDate>,
    pub message: String,
}

/// Somebody who pays, with everything they may be called in such a file.
#[derive(Debug, Clone)]
pub struct Payer<K> {
    pub id: K,
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    /// By the payer's reference.
    Reference,
    /// By what was sent along.
    Echo,
    /// The provider did not bring it in.
    Skipped,
    Nobody,
    /// It fits more than one payer, so none is taken.
    Several,
    /// The two ways to find the payer lead to two people.
    Disagrees,
    NoToken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Joined<K> {
    pub row: Output,
    pub by: Match,
    pub payer: Option<K>,
}

fn plain(heading: &str) -> String {
    heading.trim_start_matches('\u{feff}').chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase()
}

/// Reads the file by its headings, in any order. New columns are ignored.
pub fn read_output(bytes: &[u8]) -> Result<Vec<Output>, String> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).trim(csv::Trim::All).from_reader(bytes);
    let headings: HashMap<String, usize> =
        reader.headers().map_err(|e| format!("The file could not be read. {e}"))?.iter().enumerate().map(|(n, h)| (plain(h), n)).collect();
    let at = |names: &[&str]| names.iter().find_map(|n| headings.get(*n).copied());
    let payer = at(&["shopperreference", "payerref", "payerreference"]);
    let echo = at(&["echodata", "auxechodata"]);
    if payer.is_none() && echo.is_none() {
        return Err("There is no column with the shopper reference or the echo data, so Harbor can't match anyone in this file.".into());
    }
    let token = at(&["recurringdetailreference", "storedpaymentmethodid", "tokenref", "token"])
        .ok_or("There is no column with the reference of the stored card or bank account.")?;
    let (status, account, four) = (at(&["status"]), at(&["merchantaccount", "merchantaccountcode"]), at(&["cardsummary", "lastfour"]));
    let (brand, month, year, message) =
        (at(&["paymentmethodvariant", "brand", "paymentmethod"]), at(&["expirymonth"]), at(&["expiryyear"]), at(&["statusmessage"]));
    let mut out = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| format!("The file could not be read. {e}"))?;
        let line = record.position().map_or(0, csv::Position::line);
        if record.iter().all(str::is_empty) {
            continue;
        }
        if record.iter().any(holds_card_number) {
            return Err(format!("Line {line} looks like it contains a card number. Harbor never accepts card numbers. Ask for a file without them."));
        }
        let get = |n: Option<usize>| n.and_then(|n| record.get(n)).unwrap_or_default().to_string();
        let number = |n| get(n).parse::<u32>().ok();
        let expires = number(month).zip(number(year)).and_then(|(m, y)| {
            let first = NaiveDate::from_ymd_opt(if y < 100 { 2000 + y } else { y } as i32, m, 1)?;
            first.checked_add_months(Months::new(1))?.pred_opt()
        });
        let four = get(four);
        out.push(Output {
            line,
            stored: status.is_none() || get(status).eq_ignore_ascii_case("success"),
            payer_ref: get(payer),
            token: get(Some(token)),
            echo: get(echo),
            account: get(account),
            last_four: (four.len() == 4 && four.bytes().all(|b| b.is_ascii_digit())).then_some(four),
            brand: get(brand),
            expires_on: expires,
            message: get(message),
        });
    }
    Ok(out)
}

/// Finds the payer of each row. References are compared exactly, because the provider does too.
pub fn join<K: Clone + Eq + std::hash::Hash>(rows: Vec<Output>, payers: &[Payer<K>]) -> Vec<Joined<K>> {
    let mut by_name: HashMap<&str, HashSet<&K>> = HashMap::new();
    for p in payers {
        for name in p.names.iter().filter(|n| !n.is_empty()) {
            by_name.entry(name).or_default().insert(&p.id);
        }
    }
    let find = |name: &str| by_name.get(name).map(|s| s.iter().copied().collect::<Vec<_>>()).unwrap_or_default();
    rows.into_iter()
        .map(|row| {
            let (reference, echo) = (find(&row.payer_ref), find(&row.echo));
            let (by, payer) = match (reference.as_slice(), echo.as_slice()) {
                _ if !row.stored => (Match::Skipped, None),
                _ if row.token.is_empty() => (Match::NoToken, None),
                ([one], []) => (Match::Reference, Some((*one).clone())),
                ([one], [other]) if one == other => (Match::Reference, Some((*one).clone())),
                ([], [one]) => (Match::Echo, Some((*one).clone())),
                ([_], [_]) => (Match::Disagrees, None),
                ([], []) => (Match::Nobody, None),
                _ => (Match::Several, None),
            };
            Joined { row, by, payer }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "status, paymentMethodVariant, shopperReference, recurringDetailReference, alias, expiryMonth, expiryYear, cardSummary, echodata, statusMessage, somethingNew\n\
        Success,visa,payer-1,8415000000000001,A1,3,2031,4242,,,x\n\
        Success,mc,unknown,8415000000000002,A2,12,2030,1111,old-2,,x\n\
        Skipped,visa,payer-3,,A3,,,,,Card has expired,x\n\
        Success,visa,Payer-1,8415000000000004,A4,1,2031,4242,,,x\n\
        Success,visa,payer-1,8415000000000005,A5,1,2031,4242,old-2,,x\n";

    #[test]
    fn an_output_file_is_joined_by_reference_or_echo() {
        let payers = [Payer { id: 1, names: vec!["payer-1".into()] }, Payer { id: 2, names: vec!["payer-2".into(), "old-2".into()] }];
        let joined = join(read_output(FILE.as_bytes()).unwrap(), &payers);
        assert_eq!(
            joined.iter().map(|j| (j.row.line, j.by, j.payer)).collect::<Vec<_>>(),
            [(2, Match::Reference, Some(1)), (3, Match::Echo, Some(2)), (4, Match::Skipped, None), (5, Match::Nobody, None), (6, Match::Disagrees, None)]
        );
        assert_eq!((joined[0].row.expires_on, joined[0].row.last_four.as_deref()), (NaiveDate::from_ymd_opt(2031, 3, 31), Some("4242")));
        assert_eq!(joined[2].row.message, "Card has expired");
    }

    #[test]
    fn two_payers_with_one_reference_are_not_told_apart() {
        let payers = [Payer { id: 1, names: vec!["payer-1".into()] }, Payer { id: 2, names: vec!["payer-1".into()] }];
        assert_eq!(join(read_output(FILE.as_bytes()).unwrap(), &payers)[0].by, Match::Several);
    }

    #[test]
    fn a_file_that_cannot_be_joined_or_holds_card_numbers_is_refused() {
        assert!(read_output(b"status,token\nSuccess,T1\n").unwrap_err().contains("shopper reference"));
        assert!(read_output(b"shopperReference\nP1\n").unwrap_err().contains("stored card"));
        let refused = read_output(b"shopperReference,token\nP1,4111 1111 1111 1111\n").unwrap_err();
        assert!(refused.contains("Line 2") && !refused.contains("4111"));
    }
}
