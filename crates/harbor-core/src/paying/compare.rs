//! Holding what Harbor would charge against what the old system really charged, membership by
//! membership and period by period. A payer may rightly have several charges in a month, so
//! charges are never counted by person.

use std::collections::HashMap;
use std::hash::Hash;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChargeTaken {
    Paid,
    Declined,
}

/// One charge of the old system's last run.
#[derive(Debug, Clone)]
pub struct Was<K> {
    pub line: u64,
    /// Some lists only name the payer.
    pub membership: Option<K>,
    pub payer: K,
    pub from: Option<NaiveDate>,
    pub method: Option<K>,
    pub amount_minor: i64,
    pub taken: ChargeTaken,
}

/// One charge Harbor would make for the same time.
#[derive(Debug, Clone)]
pub struct Would<K> {
    pub membership: K,
    pub payer: K,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub method: Option<K>,
    pub amount_minor: i64,
}

/// Something known about a membership that rightly makes the two differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The payer changed how they pay after the old system's run.
    MethodChanged,
    FreePeriod {
        from: NaiveDate,
        to: Option<NaiveDate>,
    },
    Frozen {
        from: NaiveDate,
        to: Option<NaiveDate>,
    },
    CreditUsed {
        amount_minor: i64,
    },
    PaidAtDesk {
        amount_minor: i64,
    },
    PaidOnJoining {
        amount_minor: i64,
    },
    /// Already paid through this day, ahead of time.
    PaidAhead {
        through: NaiveDate,
    },
    /// It ended after the old system's run.
    Ended {
        on: NaiveDate,
    },
    PriceChanged {
        on: NaiveDate,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LastRunKind {
    Same,
    OtherMethod,
    OtherAmount,
    /// Charged there and not here: a payment that would be missed.
    OnlyThere,
    /// Charged here and not there: a payment that may be one too many.
    OnlyHere,
    /// The old system itself took this period more than once.
    TwiceThere,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Compared<K> {
    pub kind: LastRunKind,
    pub membership: Option<K>,
    pub payer: K,
    pub from: Option<NaiveDate>,
    pub there_minor: i64,
    pub here_minor: i64,
    pub there_method: Option<K>,
    pub here_method: Option<K>,
    pub lines: Vec<u64>,
    /// What explains it. Without one it stops the switch until a person looked at it.
    pub reason: Option<Reason>,
}

fn overlaps(from: NaiveDate, to: Option<NaiveDate>, w: (NaiveDate, NaiveDate)) -> bool {
    from <= w.1 && to.is_none_or(|t| t >= w.0)
}

/// The first known reason that fully explains a difference. One that explains only a part does not count.
fn explain(kind: LastRunKind, there: i64, here: i64, days: Option<(NaiveDate, NaiveDate)>, known: &[Reason]) -> Option<Reason> {
    let within = |from, to| days.is_some_and(|d| overlaps(from, to, d));
    known.iter().copied().find(|r| match (*r, kind) {
        (Reason::MethodChanged, LastRunKind::OtherMethod) => true,
        (Reason::FreePeriod { from, to } | Reason::Frozen { from, to }, LastRunKind::OtherAmount | LastRunKind::OnlyThere) => here < there && within(from, to),
        (Reason::FreePeriod { from, to } | Reason::Frozen { from, to }, LastRunKind::OnlyHere) => within(from, to),
        (
            Reason::CreditUsed { amount_minor } | Reason::PaidAtDesk { amount_minor } | Reason::PaidOnJoining { amount_minor },
            LastRunKind::OtherAmount | LastRunKind::OnlyHere,
        ) => here - there == amount_minor,
        (Reason::PaidAhead { through }, LastRunKind::OnlyHere | LastRunKind::OnlyThere) => days.is_none_or(|d| d.1 <= through),
        (Reason::Ended { on }, LastRunKind::OnlyThere | LastRunKind::OtherAmount) => here < there && days.is_none_or(|d| on <= d.1),
        (Reason::PriceChanged { on }, LastRunKind::OtherAmount) => within(on, None),
        _ => false,
    })
}

/// The membership, the payer and the first day of what was paid for.
type Charge<K> = (Option<K>, K, Option<NaiveDate>);

/// Compares two runs of the same time. `known` holds what is known by membership.
pub fn compare<K: Clone + Eq + Hash + Ord>(was: &[Was<K>], would: &[Would<K>], known: &HashMap<K, Vec<Reason>>) -> Vec<Compared<K>> {
    let mut out = Vec::new();
    let mut left: Vec<Option<&Would<K>>> = would.iter().map(Some).collect();
    // A declined charge and its later tries are one charge. Two that were paid are not.
    let mut order: Vec<Charge<K>> = Vec::new();
    let mut groups: HashMap<Charge<K>, Vec<&Was<K>>> = HashMap::new();
    for w in was {
        // Without a membership to go by, each row is a charge of its own.
        let key = (w.membership.clone(), w.payer.clone(), w.from);
        let group = groups.entry(key.clone()).or_default();
        if group.is_empty() {
            order.push(key);
        }
        group.push(w);
    }
    // Rows that name a membership choose first.
    order.sort_by_key(|k| k.0.is_none());
    let mut hold = |rows: &[&Was<K>], w: &Was<K>, twice: bool| {
        let there = if twice { rows.iter().filter(|r| r.taken == ChargeTaken::Paid).map(|r| r.amount_minor).sum() } else { w.amount_minor };
        let fits = |x: &Would<K>| match &w.membership {
            Some(m) => x.membership == *m && x.payer == w.payer && w.from.is_none_or(|f| x.from <= f && f <= x.to),
            None => x.payer == w.payer && w.from.is_none_or(|f| x.from <= f && f <= x.to),
        };
        let found = |exact: bool, left: &[Option<&Would<K>>]| left.iter().position(|x| x.is_some_and(|x| fits(x) && (!exact || x.amount_minor == there)));
        let at = found(true, &left).or_else(|| found(false, &left).filter(|_| w.membership.is_some()));
        let here = at.and_then(|n| left[n].take());
        let methods_differ = matches!((&w.method, here.and_then(|h| h.method.as_ref())), (Some(a), b) if b != Some(a));
        let kind = match here {
            _ if twice => LastRunKind::TwiceThere,
            None => LastRunKind::OnlyThere,
            Some(h) if h.amount_minor != there => LastRunKind::OtherAmount,
            Some(_) if methods_differ => LastRunKind::OtherMethod,
            Some(_) => LastRunKind::Same,
        };
        let membership = w.membership.clone().or_else(|| here.map(|h| h.membership.clone()));
        let days = here.map(|h| (h.from, h.to)).or_else(|| w.from.map(|f| (f, f)));
        let here_minor = here.map_or(0, |h| h.amount_minor);
        let reasons = membership.as_ref().and_then(|m| known.get(m)).map(Vec::as_slice).unwrap_or_default();
        out.push(Compared {
            kind,
            payer: w.payer.clone(),
            from: w.from.or_else(|| here.map(|h| h.from)),
            there_minor: there,
            here_minor,
            there_method: w.method.clone(),
            here_method: here.and_then(|h| h.method.clone()),
            lines: rows.iter().map(|r| r.line).collect(),
            reason: explain(kind, there, here_minor, days, reasons),
            membership,
        });
    };
    for key in &order {
        let rows = &groups[key];
        if key.0.is_none() {
            rows.iter().for_each(|w| hold(&[w], w, false));
            continue;
        }
        let paid = rows.iter().filter(|r| r.taken == ChargeTaken::Paid).count();
        let telling = rows.iter().rev().find(|r| r.taken == ChargeTaken::Paid).or(rows.last());
        if let Some(w) = telling {
            hold(rows, w, paid > 1);
        }
    }
    for h in left.into_iter().flatten().filter(|h| h.amount_minor != 0) {
        let reasons = known.get(&h.membership).map(Vec::as_slice).unwrap_or_default();
        out.push(Compared {
            kind: LastRunKind::OnlyHere,
            membership: Some(h.membership.clone()),
            payer: h.payer.clone(),
            from: Some(h.from),
            there_minor: 0,
            here_minor: h.amount_minor,
            there_method: None,
            here_method: h.method.clone(),
            lines: Vec::new(),
            reason: explain(LastRunKind::OnlyHere, 0, h.amount_minor, Some((h.from, h.to)), reasons),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(t: &str) -> NaiveDate {
        t.parse().unwrap()
    }
    fn was(line: u64, membership: Option<&'static str>, payer: &'static str, method: &'static str, amount_minor: i64) -> Was<&'static str> {
        Was { line, membership, payer, from: Some(d("2030-03-01")), method: Some(method), amount_minor, taken: ChargeTaken::Paid }
    }
    fn would(membership: &'static str, payer: &'static str, method: &'static str, amount_minor: i64) -> Would<&'static str> {
        Would { membership, payer, from: d("2030-03-01"), to: d("2030-03-31"), method: Some(method), amount_minor }
    }
    fn kinds(out: &[Compared<&'static str>]) -> Vec<(LastRunKind, bool)> {
        out.iter().map(|c| (c.kind, c.reason.is_some())).collect()
    }

    #[test]
    fn several_charges_of_one_payer_are_not_doubles() {
        let there = [was(2, Some("M1"), "P1", "T1", 12_900), was(3, Some("M2"), "P1", "T1", 12_900), was(4, Some("M3"), "P1", "T2", 4_900)];
        let here = [would("M1", "P1", "T1", 12_900), would("M2", "P1", "T1", 12_900), would("M3", "P1", "T2", 4_900)];
        assert_eq!(kinds(&compare(&there, &here, &HashMap::new())), [(LastRunKind::Same, false); 3]);
    }

    #[test]
    fn each_kind_of_difference_is_named() {
        let there = [was(2, Some("M1"), "P1", "T1", 12_900), was(3, Some("M2"), "P2", "T2", 12_900), was(4, Some("M3"), "P3", "T3", 12_900)];
        let here = [would("M1", "P1", "T9", 12_900), would("M2", "P2", "T2", 9_900), would("M4", "P4", "T4", 5_000)];
        let out = compare(&there, &here, &HashMap::new());
        assert_eq!(
            kinds(&out),
            [(LastRunKind::OtherMethod, false), (LastRunKind::OtherAmount, false), (LastRunKind::OnlyThere, false), (LastRunKind::OnlyHere, false)]
        );
        assert_eq!((out[1].there_minor, out[1].here_minor, out[1].lines.as_slice()), (12_900, 9_900, [3].as_slice()));
    }

    #[test]
    fn a_period_paid_twice_there_is_said_and_a_retry_is_not_a_double() {
        let declined = Was { taken: ChargeTaken::Declined, ..was(2, Some("M1"), "P1", "T1", 12_900) };
        let here = [would("M1", "P1", "T1", 12_900)];
        assert_eq!(kinds(&compare(&[declined, was(3, Some("M1"), "P1", "T1", 12_900)], &here, &HashMap::new())), [(LastRunKind::Same, false)]);
        let twice = compare(&[was(2, Some("M1"), "P1", "T1", 12_900), was(3, Some("M1"), "P1", "T1", 12_900)], &here, &HashMap::new());
        assert_eq!((twice[0].kind, twice[0].there_minor, twice.len()), (LastRunKind::TwiceThere, 25_800, 1));
    }

    #[test]
    fn a_reason_counts_only_when_it_explains_all_of_it() {
        let month = |r| HashMap::from([("M1", vec![r])]);
        let paid = [was(2, Some("M1"), "P1", "T1", 10_000)];
        let run = |there: &[Was<&'static str>], here: &[Would<&'static str>], r| compare(there, here, &month(r))[0].reason.is_some();
        assert!(run(&paid, &[would("M1", "P1", "T1", 12_900)], Reason::CreditUsed { amount_minor: 2_900 }));
        assert!(!run(&paid, &[would("M1", "P1", "T1", 12_900)], Reason::CreditUsed { amount_minor: 2_000 }));
        assert!(run(&[], &[would("M1", "P1", "T1", 12_900)], Reason::PaidAtDesk { amount_minor: 12_900 }));
        assert!(run(&[], &[would("M1", "P1", "T1", 12_900)], Reason::PaidAhead { through: d("2030-03-31") }));
        assert!(!run(&[], &[would("M1", "P1", "T1", 12_900)], Reason::PaidAhead { through: d("2030-03-15") }));
        assert!(run(&[], &[would("M1", "P1", "T1", 12_900)], Reason::FreePeriod { from: d("2030-03-01"), to: Some(d("2030-03-31")) }));
        assert!(!run(&[], &[would("M1", "P1", "T1", 12_900)], Reason::Frozen { from: d("2030-01-01"), to: Some(d("2030-02-28")) }));
        assert!(run(&paid, &[], Reason::Ended { on: d("2030-02-28") }));
        assert!(run(&paid, &[would("M1", "P1", "T7", 10_000)], Reason::MethodChanged));
        // A free month there does not explain a higher price here.
        assert!(!run(&paid, &[would("M1", "P1", "T1", 12_900)], Reason::FreePeriod { from: d("2030-03-01"), to: None }));
    }

    #[test]
    fn a_list_that_names_only_payers_is_matched_by_amount() {
        let there = [was(2, None, "P1", "T1", 4_900), was(3, None, "P1", "T1", 12_900), was(4, None, "P1", "T1", 700)];
        let here = [would("M1", "P1", "T1", 12_900), would("M2", "P1", "T1", 4_900)];
        let out = compare(&there, &here, &HashMap::new());
        assert_eq!(kinds(&out), [(LastRunKind::Same, false), (LastRunKind::Same, false), (LastRunKind::OnlyThere, false)]);
        assert_eq!((out[0].membership, out[1].membership), (Some("M2"), Some("M1")));
    }
}
