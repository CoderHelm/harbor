//! Which days of a membership nobody has billed, and which were billed twice. A missed day that nobody
//! sees is as bad as a double one.

use std::collections::BTreeMap;

use chrono::NaiveDate;

/// The first and the last day.
pub type Range = (NaiveDate, NaiveDate);

/// How often each stretch of days is covered.
fn covered(ranges: &[Range]) -> Vec<(Range, i32)> {
    let mut steps: BTreeMap<NaiveDate, i32> = BTreeMap::new();
    for (from, to) in ranges.iter().filter(|(from, to)| from <= to) {
        *steps.entry(*from).or_default() += 1;
        if let Some(after) = to.succ_opt() {
            *steps.entry(after).or_default() -= 1;
        }
    }
    let (mut out, mut open): (Vec<(Range, i32)>, Option<NaiveDate>) = (Vec::new(), None);
    let mut times = 0;
    for (day, step) in steps {
        if let (Some(from), Some(to)) = (open, day.pred_opt())
            && times > 0
        {
            out.push(((from, to), times));
        }
        times += step;
        open = Some(day);
    }
    out
}

fn joined(ranges: impl Iterator<Item = Range>) -> Vec<Range> {
    let mut out: Vec<Range> = Vec::new();
    for (from, to) in ranges {
        match out.last_mut() {
            Some(last) if last.1.succ_opt() == Some(from) => last.1 = to,
            _ => out.push((from, to)),
        }
    }
    out
}

/// Days up to today on which something was to be paid and that nobody has billed, holes in the middle too.
/// `live` are the days the membership costs something. All of them stay on the list until somebody bills them
/// or a person says why not.
pub fn unbilled(live: &[Range], billed: &[Range], today: NaiveDate) -> Vec<Range> {
    let mut out = Vec::new();
    for ((from, to), _) in covered(live) {
        let to = to.min(today);
        let mut next = Some(from);
        for ((a, b), _) in covered(billed) {
            let Some(day) = next.filter(|d| *d <= to) else { break };
            if a > to {
                break;
            }
            if let Some(before) = a.pred_opt().filter(|p| *p >= day) {
                out.push((day, before));
            }
            next = if b >= day { b.succ_opt() } else { next };
        }
        if let Some(day) = next.filter(|d| *d <= to) {
            out.push((day, to));
        }
    }
    joined(out.into_iter())
}

/// Days that are on more than one bill, whoever made them.
pub fn twice(billed: &[Range]) -> Vec<Range> {
    joined(covered(billed).into_iter().filter(|(_, times)| *times > 1).map(|(range, _)| range))
}
