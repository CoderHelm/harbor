//! What a member owes, worked out as a person would with a calendar.

use chrono::{Datelike, Months, NaiveDate};

/// Everything owed for the whole months from `from` through the month of `through`.
pub fn months(price: i64, from: NaiveDate, through: NaiveDate) -> i64 {
    assert_eq!(from.day(), 1, "only whole months are worked out here");
    let (mut month, mut owed) = (from, 0);
    while month <= through {
        owed += price;
        month = month + Months::new(1);
    }
    owed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_month_that_has_begun_counts_once() {
        let day = |m, d| NaiveDate::from_ymd_opt(2031, m, d).unwrap();
        assert_eq!(months(12_900, day(3, 1), day(2, 28)), 0);
        assert_eq!(months(12_900, day(3, 1), day(3, 1)), 12_900);
        assert_eq!(months(12_900, day(3, 1), day(3, 31)), 12_900);
        assert_eq!(months(12_900, day(3, 1), day(5, 1)), 38_700);
    }
}
