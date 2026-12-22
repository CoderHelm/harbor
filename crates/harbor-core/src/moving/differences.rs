//! Two bills for the same month, side by side: which payers differ, and the few causes behind it.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// A payer whose two bills differ, with what Harbor knows that may explain it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Differs {
    /// Stays the same from month to month, so that a reason given once is remembered.
    pub key: String,
    pub person_id: Option<String>,
    /// The payer as the file writes it, or their name in Harbor.
    pub payer: String,
    pub here_minor: i64,
    pub there_minor: i64,
    pub lines: Vec<u64>,
    pub facts: Facts,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Facts {
    /// Harbor knows nobody by what the file says.
    pub unknown: bool,
    pub unreadable: bool,
    /// Somebody else pays for this person in Harbor.
    pub paid_by_other: bool,
    pub frozen: bool,
    pub ended: bool,
    /// A membership starts, ends, or is frozen for part of the month.
    pub part_of_month: Option<NaiveDate>,
    pub yearly: bool,
    pub owed_minor: i64,
    /// The plan, when the payer has only one.
    pub plan: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Cause {
    pub key: String,
    pub title: String,
    /// What it usually is, and what to do about it.
    pub advice: String,
    pub payers: Vec<Differs>,
    pub here_minor: i64,
    pub there_minor: i64,
    /// Why this is right as it is, and who said so.
    pub reason: Option<String>,
    pub reason_by: Option<String>,
}

const TITLES: &[(&str, &str, &str)] = &[
    (
        "unknown",
        "Harbor does not know these payers",
        "Compare the member numbers in both files. Often the payer is a parent or a company that was not in the export of people.",
    ),
    ("unreadable", "The amount could not be read", "Open the file at these lines and correct the amount."),
    (
        "paid_by_other",
        "Somebody else pays for them in Harbor",
        "Look at who is the payer in your present system. If a parent pays, the membership needs the parent's member number.",
    ),
    ("frozen", "Frozen in Harbor", "See whether the freeze is still on in your present system, and whether you bill a small amount while a member is frozen."),
    ("ended", "Ended in Harbor", "See whether the membership ended in your present system. A last bill after the end is a common reason."),
    (
        "part_of_month",
        "Started, ended or paused within the month",
        "Your present system may bill part of a month another way than by the day. Decide which way Harbor should follow.",
    ),
    ("yearly", "Pays once a year", "A yearly payer is billed only in the month it falls due. Compare the last day already billed."),
    ("tax", "The amounts there have tax in them", "Send the same report without tax, or note the rate here."),
    ("plan", "Everyone on one plan differs by the same amount", "The price of this plan changed on one side, or a fee is part of the price there."),
    ("owed", "An older debt was added there", "The bill there includes what was already owed. Harbor keeps that apart as a balance."),
    ("rounding", "A cent or two", "The two systems round in a different place."),
    ("only_here", "Billed in Harbor only", "Find one of them in your present system. Usually the price is zero there, or the membership is on hold."),
    ("only_there", "Billed there only", "Find one of them in Harbor. Usually a membership is missing from the export."),
    ("other", "No common cause", "Look at them one by one."),
];

/// Sorts differences into causes, the largest first. Each payer is in exactly one.
pub fn causes(differ: Vec<Differs>) -> Vec<Cause> {
    // The same ratio for many payers is tax. For one it is a coincidence.
    let ratio = |d: &Differs| {
        (d.here_minor > 0 && d.there_minor > d.here_minor).then(|| (d.there_minor - d.here_minor) * 1000 / d.here_minor).filter(|r| (10..=300).contains(r))
    };
    let mut ratios: BTreeMap<i64, (usize, Vec<i64>)> = BTreeMap::new();
    let mut by_plan: BTreeMap<(String, i64), usize> = BTreeMap::new();
    for d in &differ {
        if let Some(r) = ratio(d) {
            let seen = ratios.entry(r).or_default();
            seen.0 += 1;
            if !seen.1.contains(&d.here_minor) {
                seen.1.push(d.here_minor);
            }
        }
        if let (Some(plan), true) = (&d.facts.plan, d.here_minor != 0 && d.there_minor != 0) {
            *by_plan.entry((plan.clone(), d.there_minor - d.here_minor)).or_default() += 1;
        }
    }
    let mut out: BTreeMap<String, Vec<Differs>> = BTreeMap::new();
    for d in differ {
        let gap = d.there_minor - d.here_minor;
        let same_ratio = ratio(&d).and_then(|r| ratios.get(&r)).is_some_and(|(n, prices)| *n >= 3 && prices.len() >= 2);
        let plan = d.facts.plan.clone().filter(|p| by_plan.get(&(p.clone(), gap)).is_some_and(|n| *n >= 2));
        let f = &d.facts;
        let none_here = d.here_minor == 0;
        let known = [
            (f.unreadable, "unreadable"),
            (f.unknown, "unknown"),
            (gap.abs() <= 2, "rounding"),
            (none_here && f.paid_by_other, "paid_by_other"),
            (none_here && f.frozen, "frozen"),
            (none_here && f.ended, "ended"),
            (f.owed_minor != 0 && gap == f.owed_minor, "owed"),
            (same_ratio, "tax"),
            (f.part_of_month.is_some(), "part_of_month"),
            (f.yearly, "yearly"),
        ];
        let key = match (known.into_iter().find(|k| k.0), plan) {
            (Some((_, key)), _) => key.to_string(),
            (None, Some(plan)) => format!("plan:{plan}:{gap}"),
            _ if d.there_minor == 0 => "only_here".into(),
            _ if none_here => "only_there".into(),
            _ => "other".into(),
        };
        out.entry(key).or_default().push(d);
    }
    let mut out: Vec<Cause> = out
        .into_iter()
        .map(|(key, mut payers)| {
            payers.sort_by_key(|d| (std::cmp::Reverse((d.here_minor - d.there_minor).abs()), d.payer.clone()));
            let (kind, plan) = key.split_once(':').map_or((key.as_str(), None), |(k, rest)| (k, rest.rsplit_once(':').map(|r| r.0)));
            let (_, title, advice) = TITLES.iter().find(|t| t.0 == kind).copied().unwrap_or(TITLES[TITLES.len() - 1]);
            Cause {
                title: plan.map_or_else(|| title.into(), |p| format!("Everyone on {p} differs by the same amount")),
                advice: advice.into(),
                here_minor: payers.iter().map(|d| d.here_minor).sum(),
                there_minor: payers.iter().map(|d| d.there_minor).sum(),
                reason: None,
                reason_by: None,
                payers,
                key,
            }
        })
        .collect();
    out.sort_by_key(|c| std::cmp::Reverse(c.payers.len()));
    out
}
