//! What a lookup at the payment provider says about a stored way to pay.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// What Harbor holds, from the old system's list.
#[derive(Debug, Clone, Default)]
pub struct Expected {
    pub token: String,
    pub kind: String,
    pub last_four: Option<String>,
}

/// What the provider holds for the payer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Listed {
    pub token: String,
    /// `card` or `bank`.
    pub kind: String,
    /// What a member would recognize, such as `Visa ending 4242`.
    pub label: String,
    pub last_four: Option<String>,
    pub expires_on: Option<NaiveDate>,
    /// Whether it may be charged without the payer being there.
    pub recurring: bool,
    /// The same for everybody who pays with this bank account. The number cannot be read from it.
    #[serde(default)]
    pub same_account: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Finding {
    /// The provider has it, and it can be charged at the next run.
    Matched,
    Expired,
    /// It expires before the next run.
    Expiring,
    /// The provider has it, with other last four digits.
    OtherLastFour,
    /// The provider knows the payer and not this reference, and has one that fits.
    OtherReference,
    /// The provider knows the payer and has several it could be.
    Several,
    /// Found in another of the club's accounts at the provider.
    WrongAccount,
    /// Stored only for when the payer is there.
    NotForSubscriptions,
    NotFound,
    /// There is no reference for the payer, and without one nothing can be looked up.
    NoPayer,
}

impl Finding {
    pub const ALL: &'static [Self] = &[
        Self::Matched,
        Self::Expired,
        Self::Expiring,
        Self::OtherLastFour,
        Self::OtherReference,
        Self::Several,
        Self::WrongAccount,
        Self::NotForSubscriptions,
        Self::NotFound,
        Self::NoPayer,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::Expired => "expired",
            Self::Expiring => "expiring",
            Self::OtherLastFour => "other_last_four",
            Self::OtherReference => "other_reference",
            Self::Several => "several",
            Self::WrongAccount => "wrong_account",
            Self::NotForSubscriptions => "not_for_subscriptions",
            Self::NotFound => "not_found",
            Self::NoPayer => "no_payer",
        }
    }
}

/// Judges one way to pay by what the provider listed for its payer. When the reference is
/// wrong and only one of theirs fits, that one is given back for a person to accept.
pub fn judge<'a>(e: &Expected, listed: &'a [Listed], next_run: NaiveDate, today: NaiveDate) -> (Finding, Option<&'a Listed>) {
    if let Some(l) = listed.iter().find(|l| l.token == e.token) {
        let finding = if !l.recurring {
            Finding::NotForSubscriptions
        } else if l.expires_on.is_some_and(|d| d < today) {
            Finding::Expired
        } else if matches!((&e.last_four, &l.last_four), (Some(a), Some(b)) if a != b) {
            Finding::OtherLastFour
        } else if l.expires_on.is_some_and(|d| d < next_run) {
            Finding::Expiring
        } else {
            Finding::Matched
        };
        return (finding, Some(l));
    }
    let fits = |l: &&Listed| {
        l.recurring && l.kind == e.kind && l.expires_on.is_none_or(|d| d >= next_run) && e.last_four.as_ref().is_none_or(|f| Some(f) == l.last_four.as_ref())
    };
    let fit: Vec<_> = listed.iter().filter(fits).collect();
    match fit.as_slice() {
        [one] => (Finding::OtherReference, Some(one)),
        [] => (Finding::NotFound, None),
        _ => (Finding::Several, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(t: &str) -> NaiveDate {
        t.parse().unwrap()
    }
    fn has(token: &str, last: &str, expires: &str) -> Listed {
        Listed {
            token: token.into(),
            kind: "card".into(),
            label: format!("Visa ending {last}"),
            last_four: Some(last.into()),
            expires_on: Some(d(expires)),
            recurring: true,
            same_account: None,
        }
    }
    fn code(e: &Expected, listed: &[Listed]) -> &'static str {
        judge(e, listed, d("2030-04-01"), d("2030-03-10")).0.code()
    }

    #[test]
    fn every_case_has_its_own_finding() {
        let e = Expected { token: "T1".into(), kind: "card".into(), last_four: Some("4242".into()) };
        assert_eq!(code(&e, &[has("T1", "4242", "2031-01-31"), has("T2", "1111", "2031-01-31")]), "matched");
        assert_eq!(code(&e, &[has("T1", "4242", "2030-02-28")]), "expired");
        assert_eq!(code(&e, &[has("T1", "4242", "2030-03-31")]), "expiring");
        assert_eq!(code(&e, &[has("T1", "1111", "2031-01-31")]), "other_last_four");
        assert_eq!(code(&e, &[Listed { recurring: false, ..has("T1", "4242", "2031-01-31") }]), "not_for_subscriptions");
        assert_eq!(code(&e, &[]), "not_found");
        assert_eq!(code(&e, &[has("T9", "1111", "2031-01-31")]), "not_found");
        assert_eq!(code(&e, &[has("T8", "4242", "2031-01-31"), has("T9", "4242", "2031-01-31")]), "several");
    }

    #[test]
    fn a_number_that_is_not_the_providers_offers_the_one_that_fits() {
        let e = Expected { token: "agreement 1008".into(), kind: "card".into(), last_four: None };
        let listed = [has("T8", "4242", "2031-01-31"), Listed { kind: "bank".into(), ..has("T9", "6789", "2031-01-31") }];
        let (finding, one) = judge(&e, &listed, d("2030-04-01"), d("2030-03-10"));
        assert_eq!((finding, one.map(|l| l.token.as_str())), (Finding::OtherReference, Some("T8")));
    }
}
