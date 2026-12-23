//! Who has to come along when some people are chosen.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = MoveTie)]
pub enum Tie {
    /// The other pays for them.
    PaidBy,
    /// They pay for the other.
    PaysFor,
    /// Both are on one membership.
    SameMembership,
    /// The other may act for them, such as a parent.
    LookedAfterBy,
    SameHousehold,
}

impl Tie {
    /// Money never comes apart: who pays, what they pay for, and everyone it covers.
    pub fn must(self) -> bool {
        matches!(self, Tie::PaidBy | Tie::PaysFor | Tie::SameMembership)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub tie: Tie,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comes {
    pub id: String,
    /// Who brings them and how. Empty for the ones that were chosen.
    pub because: Option<(String, Tie)>,
}

/// A person cannot stay behind while the other comes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    pub comes: String,
    pub left_out: String,
    pub tie: Tie,
}

/// Everyone who comes when these are chosen, nearest first. Someone tied only by family may be left out.
pub fn together(chosen: &[String], left_out: &HashSet<String>, links: &[Link]) -> Result<Vec<Comes>, Split> {
    let mut by: HashMap<&str, Vec<&Link>> = HashMap::new();
    for l in links {
        by.entry(&l.from).or_default().push(l);
    }
    // A tie of money is followed first, so that it is the reason shown.
    by.values_mut().for_each(|l| l.sort_by_key(|l| !l.tie.must()));
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    let mut next: VecDeque<&str> = VecDeque::new();
    for id in chosen {
        if seen.insert(id) {
            out.push(Comes { id: id.clone(), because: None });
            next.push_back(id);
        }
    }
    while let Some(id) = next.pop_front() {
        for l in by.get(id).into_iter().flatten() {
            if left_out.contains(&l.to) {
                if l.tie.must() {
                    return Err(Split { comes: id.into(), left_out: l.to.clone(), tie: l.tie });
                }
                continue;
            }
            if seen.insert(&l.to) {
                out.push(Comes { id: l.to.clone(), because: Some((id.into(), l.tie)) });
                next.push_back(&l.to);
            }
        }
    }
    Ok(out)
}
