//! What a connection can do for each kind of data, in words. The same for the page that connects a system and for every club.

use harbor_core::acting::{About, Kind, find};
use serde::Serialize;
use utoipa::ToSchema;

use crate::connectors::{AppFound, ConnectorRights};

/// In the order in which they are shown.
pub const SHOWN: [&str; 5] = ["access", "classes", "people", "memberships", "payments"];

/// What people can do in Harbor for one kind of data while another system decides about it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AreaCan {
    /// `access`, `classes`, `people`, `memberships` or `payments`.
    pub area: String,
    /// What the connection does there, in a sentence. Empty when it does nothing.
    pub can: String,
    /// Why it cannot be turned on. Null when it can.
    pub why_not: Option<String>,
    /// Rights that the key does not have. It cannot be turned on without them.
    pub lacks: Vec<String>,
}

/// Why no system gets this from Harbor.
pub fn always_not(area: &str) -> Option<&'static str> {
    match area {
        "payments" => Some("Payments stay in your current system until Harbor can rule out a charge by both systems."),
        "documents" => Some("Documents are transferred with the switch."),
        _ => None,
    }
}

/// Payments go only to the invented system, until another one is shown to charge a debt once with a test payer.
fn pays(about: &About) -> bool {
    about.passes(Kind::Pay)
}

/// What it does there, one part of a sentence each.
fn parts(area: &str, about: &About) -> Vec<&'static str> {
    let kinds: &[(Kind, &str)] = match area {
        "access" => {
            let mut all = Vec::new();
            if about.knows_codes {
                all.push("reads codes and cards");
            }
            if about.knows_entry {
                all.push("asks who may come in");
            }
            if !all.is_empty() && about.can(Kind::WriteVisit).is_some() {
                all.push("records visits");
            }
            if !all.is_empty() && about.can(Kind::GiveCard).is_some() && about.can(Kind::EndCard).is_some() {
                all.push("adds and ends cards");
            }
            return all;
        }
        "classes" => &[(Kind::Book, "books"), (Kind::CancelBooking, "cancels"), (Kind::ShowUp, "marks who came")],
        "people" => &[(Kind::AddPerson, "adds members"), (Kind::ChangePerson, "changes their details")],
        "memberships" => &[
            (Kind::Join, "sells memberships"),
            (Kind::Freeze, "freezes memberships"),
            (Kind::EndFreeze, "ends freezes"),
            (Kind::CancelMembership, "cancels memberships"),
        ],
        "payments" => &[(Kind::Pay, "takes payments for what is owed there")],
        _ => &[],
    };
    kinds.iter().filter(|(kind, _)| about.passes(*kind)).map(|(_, words)| *words).collect()
}

fn sentence(parts: &[&str]) -> String {
    let Some((last, first)) = parts.split_last() else { return String::new() };
    let text = if first.is_empty() { (*last).to_string() } else { format!("{} and {last}", first.join(", ")) };
    let mut letters = text.chars();
    let start = letters.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{start}{}.", letters.as_str())
}

/// Why this cannot be passed on to that system, when it cannot.
pub fn why_not(area: &str, about: &About) -> Option<&'static str> {
    if area == "payments" && pays(about) {
        return None;
    }
    let useful = |all: &[Kind]| all.iter().any(|k| about.can(*k).is_some());
    let can = match area {
        // Marking who came is of no use where nobody can book.
        "classes" => useful(&[Kind::Book, Kind::CancelBooking]),
        _ => !parts(area, about).is_empty(),
    };
    always_not(area).or((!can).then_some("Harbor cannot make these changes in your current system."))
}

pub fn of(area: &str, about: &About, found: Option<&AppFound>) -> AreaCan {
    let missing = found.and_then(|f| f.lacks.as_ref());
    let lacks = about.rights.iter().filter(|r| r.area == area && missing.is_some_and(|m| m.iter().any(|n| n == r.name)));
    AreaCan {
        area: area.into(),
        can: sentence(&parts(area, about)),
        why_not: why_not(area, about).map(Into::into),
        lacks: lacks.map(|r| r.name.into()).collect(),
    }
}

/// Every area of a connector. None when Harbor only reads there.
pub fn all(code: &str, found: Option<&AppFound>) -> Vec<AreaCan> {
    find(code).map(|it| it.about()).map(|about| SHOWN.iter().map(|a| of(a, &about, found)).collect()).unwrap_or_default()
}

pub fn passed_on(code: &str) -> Vec<String> {
    all(code, None).into_iter().filter(|a| a.why_not.is_none()).map(|a| a.area).collect()
}

pub fn rights(code: &str) -> Vec<ConnectorRights> {
    let Some(about) = find(code).map(|it| it.about()) else { return Vec::new() };
    let of = |area: &str| about.rights.iter().filter(|r| r.area == area).map(|r| r.name.to_string()).collect::<Vec<_>>();
    let open = SHOWN.iter().filter(|a| why_not(a, &about).is_none());
    open.map(|a| ConnectorRights { area: (*a).into(), names: of(a) }).filter(|r| !r.names.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_core::acting::Connector;
    use harbor_core::acting::pretend::{self, Pretend};

    #[test]
    fn payments_go_to_no_real_system() {
        let invented = Pretend.about();
        assert_eq!(why_not("payments", &invented), None);
        let real = About { code: "another", ..invented };
        assert!(why_not("payments", &real).is_some_and(|why| why.contains("a charge by both")));
        assert_eq!(of("memberships", &real, None).can, "Freezes memberships, ends freezes and cancels memberships.", "a sale takes money too");
    }

    #[test]
    fn an_area_says_what_it_does_and_which_rights_are_missing() {
        let mut found: AppFound =
            serde_json::from_value(serde_json::json!({ "at": "2026-01-01T00:00:00Z", "whole": true, "files": [], "problems": [] })).unwrap();
        assert!(all(pretend::CODE, Some(&found)).iter().all(|a| a.lacks.is_empty()), "nobody said that one is missing");
        found.lacks = Some(vec!["Freeze memberships".into()]);
        let all = all(pretend::CODE, Some(&found));
        assert_eq!(all[1].can, "Books, cancels and marks who came.");
        let short: Vec<_> = all.iter().filter(|a| !a.lacks.is_empty()).map(|a| (a.area.as_str(), a.lacks.len())).collect();
        assert_eq!(short, [("memberships", 1)]);
        assert_eq!(sentence(&["reads codes and cards"]), "Reads codes and cards.");
    }
}
