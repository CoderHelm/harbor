//! Finds columns with bank account numbers, so that a file with one is thrown away and not kept.

use super::fields::plain;
use super::{Table, read};
use crate::check::Folder;
use crate::format::MANIFEST;

/// How long an account number is in each country that writes it the international way.
const LENGTHS: &str = "AD24 AE23 AL28 AT20 AZ28 BA20 BE16 BG22 BH22 BR29 BY28 CH21 CR22 CY28 CZ24 DE22 DK18 DO28 EE20 EG29 ES24 FI18 FO18 FR27 GB22 GE22 \
    GI23 GL18 GR27 GT28 HR21 HU28 IE22 IL23 IQ23 IS26 IT27 JO30 KW30 KZ20 LB28 LC32 LI21 LT20 LU20 LV21 MC27 MD24 ME22 MK19 MR27 MT31 MU30 NL18 NO15 PK24 \
    PL28 PS29 PT25 QA29 RO24 RS22 SA24 SC31 SE24 SI19 SK24 SM27 TN24 TR26 UA29 VA22 VG24 XK20";

/// An account number written the international way, with its check digits right.
fn international(value: &str) -> bool {
    let v: String = value.chars().filter(|c| *c != ' ').map(|c| c.to_ascii_uppercase()).collect();
    if !v.bytes().all(|b| b.is_ascii_alphanumeric()) || !v.get(..2).is_some_and(|c| LENGTHS.split_whitespace().any(|l| *l == format!("{c}{}", v.len()))) {
        return false;
    }
    let digits = v[4..].chars().chain(v[..4].chars()).filter_map(|c| c.to_digit(36));
    digits.fold(0, |rest, d| (rest * if d > 9 { 100 } else { 10 } + d) % 97) == 1
}

/// A number long enough to be a whole account and not its last four digits.
fn whole_number(value: &str) -> bool {
    let digits = value.chars().filter(char::is_ascii_digit).count();
    (6..=17).contains(&digits) && value.chars().all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '.'))
}

fn says(heading: &str, words: &[&str]) -> bool {
    let h = format!(" {} ", plain(heading));
    words.iter().any(|w| h.contains(&format!(" {w} ")))
}

/// Says which column of a folder holds bank account numbers. In Harbor's own format only what the payment
/// provider gave could be one, so nothing else is read.
pub fn bank_numbers(folder: &Folder) -> Option<String> {
    let own = folder.contains_key(MANIFEST);
    let looked_at: Folder = folder.iter().filter(|(name, _)| !own || *name == "payment_methods.csv").map(|(n, b)| (n.clone(), b.clone())).collect();
    let tables = read(&looked_at).ok()?;
    tables.iter().find_map(|t| {
        let heading = bank_column(t)?;
        Some(format!(
            "The column \"{heading}\" in {} holds bank account numbers. Harbor never keeps those, so it threw the files away. Take that column out and send them again.",
            t.name
        ))
    })
}

/// The heading of the first column that holds bank account numbers.
pub fn bank_column(table: &Table) -> Option<&str> {
    // An account number on a list of members is mostly the member's own. Beside a bank it is not.
    let banks = table.headings.iter().any(|h| says(h, &["bank", "routing", "sort code", "ach", "bsb", "iban"]));
    table.headings.iter().enumerate().find_map(|(n, heading)| {
        let named = says(heading, &["bank account", "bank number", "routing", "sort code", "iban", "ach account", "ach number"])
            || banks && says(heading, &["account number", "account no", "account"]);
        let holds = |v: &str| international(v) || named && whole_number(v);
        table.rows.iter().any(|(_, r)| r.get(n).is_some_and(|v| holds(v))).then_some(heading.as_str())
    })
}
