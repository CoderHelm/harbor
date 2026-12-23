//! Money is a whole number in the currency's smallest unit. Never a float.

/// How many decimal places a currency has, for the ones that do not have two.
pub fn decimals(currency: &str) -> u32 {
    match currency {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        _ => 2,
    }
}

/// Reads "129.00" as 12900 for a currency with two decimals. Exact or refused.
pub fn parse(text: &str, currency: &str) -> Result<i64, String> {
    let places = decimals(currency);
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !number(whole) || !number(fraction) || digits.ends_with('.') {
        return Err("is not an amount. Write it like 129.00, with no symbol and no commas".into());
    }
    let (kept, extra) = fraction.split_at(fraction.len().min(places as usize));
    if extra.bytes().any(|b| b != b'0') {
        return Err(format!("has more decimal places than {currency} allows ({places})"));
    }
    let padded = format!("{whole}{kept:0<width$}", width = places as usize);
    let value: i64 = padded.parse().map_err(|_| "is too large".to_string())?;
    Ok(if negative { -value } else { value })
}

/// Writes 129000 as "$1,290.00", the way people read it.
pub fn said(minor: i64, currency: &str) -> String {
    let plain = format(minor.saturating_abs(), currency);
    let (whole, fraction) = plain.split_at(plain.find('.').unwrap_or(plain.len()));
    let mut grouped = String::new();
    for (n, digit) in whole.chars().enumerate() {
        if n > 0 && (whole.len() - n).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = match currency {
        "USD" => "$".into(),
        "EUR" => "€".into(),
        "GBP" => "£".into(),
        other => format!("{other} "),
    };
    format!("{}{sign}{grouped}{fraction}", if minor < 0 { "-" } else { "" })
}

/// Writes 12900 as "129.00".
pub fn format(minor: i64, currency: &str) -> String {
    let places = decimals(currency) as usize;
    let digits = format!("{:0>width$}", minor.unsigned_abs(), width = places + 1);
    let (whole, fraction) = digits.split_at(digits.len() - places);
    let sign = if minor < 0 { "-" } else { "" };
    if places == 0 { format!("{sign}{whole}") } else { format!("{sign}{whole}.{fraction}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_exactly() {
        for (text, currency, minor) in [("129.00", "USD", 12900), ("0.05", "USD", 5), ("-12.50", "EUR", -1250), ("1500", "JPY", 1500), ("1.234", "KWD", 1234)] {
            assert_eq!(parse(text, currency), Ok(minor), "{text}");
            assert_eq!(format(minor, currency), text);
        }
        assert_eq!(parse("7", "USD"), Ok(700));
        assert_eq!(parse("7.500", "USD"), Ok(750));
    }

    #[test]
    fn refuses_what_it_would_have_to_guess() {
        for text in ["", "-", "1,200.00", "$5", "1.", ".5", "1.005", "1e3", "99999999999999999999"] {
            assert!(parse(text, "USD").is_err(), "{text}");
        }
        assert!(parse("10.5", "JPY").is_err());
    }
}
