use chrono::{Days, NaiveDate, Utc};

use crate::error::{Error, Result};

/// The longest span, 52 weeks. It never reaches into the year before it.
const LONGEST: i64 = 364;

/// The days a report is about, and how many days back the ones are that it is held against.
pub(super) struct Span {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub back: i64,
}

impl Span {
    /// `today` is the earliest one of the clubs. Its day is not over, so the span ends before it.
    pub fn new(today: Option<NaiveDate>, from: Option<NaiveDate>, days: Option<i64>, to: Option<NaiveDate>, against: Option<&str>) -> Result<Self> {
        let over = today.unwrap_or_else(|| Utc::now().date_naive()) - Days::new(1);
        let to = to.unwrap_or(over);
        if to > over {
            return Err(Error::invalid("to", "At some of these clubs, this day has not ended yet. Choose an earlier day."));
        }
        let days = days.unwrap_or(28);
        if !(1..=LONGEST).contains(&days) {
            return Err(Error::invalid("days", "Choose 1 to 364 days."));
        }
        if from.unwrap_or(to) < NaiveDate::from_ymd_opt(1900, 1, 1).unwrap_or_default() {
            return Err(Error::invalid("from", "Choose a later day."));
        }
        let from = from.unwrap_or(to - Days::new(days as u64 - 1));
        let length = (to - from).num_days() + 1;
        if !(1..=LONGEST).contains(&length) {
            return Err(Error::invalid("from", "Choose a period of 1 day to 52 weeks."));
        }
        // Whole weeks, so that a Monday is held against a Monday.
        let back = match against {
            None | Some("before") => (length + 6) / 7 * 7,
            Some("year") => LONGEST,
            Some(_) => return Err(Error::invalid("against", "Choose before or year.")),
        };
        Ok(Self { from, to, back })
    }
}
