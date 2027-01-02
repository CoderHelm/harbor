//! Up to which day the current system billed each membership. Harbor bills from the day after it, so a day
//! that is missing would charge again what was paid there.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{About, Seen, Unbilled, Unsettled, covered, day, drop_with, minor, named, problem, rows, unbilled};
use crate::check::{CheckedFile, Known, Problem, Row, Severity};

/// In `billed_through`, for a membership that nobody was ever billed for.
pub const NEVER: &str = "never";
/// The key in `Known` for the day the files were made.
const MADE: &str = "the day of the files";
/// The key in `Known` for memberships that a person said were never billed.
pub const ANSWERED: &str = "memberships never billed";
/// The key in `Known` for memberships of which some days were billed, by what Harbor has.
pub const BILLED: &str = "memberships billed before";
/// The key in `Known` for memberships whose last billed day a person gave in Harbor, and no file since.
pub const SAID: &str = "memberships with a day a person gave";
/// A new membership can wait this long for its first bill.
const NEW: Days = Days::new(31);
/// No bill reaches back further than last month and this one.
const REACH: Days = Days::new(62);

/// Says on which day the files were made. Without it every `never` is a question.
pub fn made_on(known: &mut Known, day: NaiveDate) {
    known.insert(MADE.into(), HashSet::from([day.to_string()]));
}

/// What stands in `Known` for an answer. With another first day it is another question.
pub fn answer(membership: &str, starts_on: NaiveDate) -> String {
    format!("{membership}\n{starts_on}")
}

/// A membership that began long ago and was never billed, by the files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Never {
    pub id: String,
    /// Who pays, by name.
    pub payer: String,
    pub starts_on: NaiveDate,
    pub amount_minor: i64,
    pub currency: String,
}

/// Refuses every membership that costs something and does not say what was billed, and every one that was never
/// billed and should have been, until a person answers for it.
pub(crate) fn settle(files: &mut [CheckedFile], seen: &mut Seen, known: &Known, harbors: bool, problems: &mut Vec<Problem>) -> (Vec<Unsettled>, Vec<Never>) {
    let made: Option<NaiveDate> = known.get(MADE).and_then(|d| d.iter().next()).and_then(|d| d.parse().ok());
    let answered = known.get(ANSWERED);
    let said = |r: &Row| known.get(SAID).is_some_and(|s| s.contains(&r.id));
    let (mut gone, mut asked, mut found) = (Vec::new(), Vec::new(), Vec::new());
    let mut ended: BTreeSet<String> = BTreeSet::new();
    {
        let about = About::read(files);
        let people: HashMap<&str, &Row> = rows(files, "people").iter().map(|r| (r.id.as_str(), r)).collect();
        for r in rows(files, "memberships") {
            let prices = about.prices(r);
            if prices.usual == 0 && prices.changes.iter().all(|c| c.2 == 0) {
                continue;
            }
            let (cause, reason) = match r.text("billed_through") {
                Some(NEVER) => {
                    let starts = day(r, "starts_on").unwrap_or_default();
                    let over = |made: NaiveDate| {
                        r.text("state") == Some("ended") && day(r, "ends_on").and_then(|d| d.checked_add_days(REACH)).is_some_and(|d| d < made)
                    };
                    let late = made.is_none_or(|made| !over(made) && starts.checked_add_days(NEW).is_some_and(|d| d < made));
                    let before = known.get(BILLED).is_some_and(|b| b.contains(&r.id));
                    if harbors || !(late || before) || answered.is_some_and(|a| a.contains(&answer(&r.id, starts))) {
                        continue;
                    }
                    let payer = r.text("payer_person_id").unwrap_or_default();
                    let who = people.get(payer).map(|p| [p.text("first_name"), p.text("last_name")].into_iter().flatten().collect::<Vec<_>>().join(" "));
                    let who = who.unwrap_or_else(|| payer.into());
                    let but = if before { "an earlier import or Harbor itself has days that were billed".into() } else { format!("the membership began on {starts}") };
                    let message = format!(
                        "billed_through says never, but {but}. If {who} was billed for it, send the last day of that. If not, somebody has to say so on the page of this import."
                    );
                    asked.push(Never {
                        id: r.id.clone(),
                        payer: who,
                        starts_on: starts,
                        amount_minor: minor(r),
                        currency: r.text("currency").unwrap_or_default().into(),
                    });
                    ("billed_through says never, and nobody has said that this is right.", message)
                }
                Some(_) => continue,
                // The day is known without the file, also of one that has ended by now.
                None if said(r) => continue,
                None if r.text("state") == Some("ended") => {
                    ended.insert(r.id.clone());
                    continue;
                }
                None => ("billed_through is empty.", "billed_through is empty, so Harbor cannot know which days were paid. Send the last day your current system billed for this membership, or never if nobody was ever billed for it.".into()),
            };
            let never = r.text("billed_through") == Some(NEVER);
            let one = problem(Severity::Refused, "memberships", Some(r), Some("billed_through"), reason);
            found.push(Problem { kind: never.then(|| cause.into()), ..one });
            let from = if never { day(r, "starts_on") } else { None };
            // A price that begins later is as good as one now.
            if prices.usual == 0 {
                seen.priced.insert(r.id.clone());
            }
            seen.broken.push(Unbilled { cause: Some(cause.into()), from, ..unbilled(&about, r) });
            gone.push(Unsettled {
                id: r.id.clone(),
                club: r.text("club_id").unwrap_or_default().into(),
                currency: r.text("currency").unwrap_or_default().into(),
                amount_minor: minor(r),
            });
        }
    }
    if !ended.is_empty() {
        let message = format!(
            "These have ended and do not say up to which day they were billed: {}. Harbor takes them as billed to their last day. What is still owed for them belongs in balances.csv.",
            named(ended.iter().map(String::as_str))
        );
        problems.push(problem(Severity::Warning, "memberships", None, None, message));
    }
    if !gone.is_empty() {
        let ids: HashSet<&str> = gone.iter().map(|u| u.id.as_str()).collect();
        // Their rows go with them, and whom they cover is still told.
        seen.covered.extend(covered(files).filter(|(membership, _)| ids.contains(membership)).map(|(m, p)| (m.into(), p.into())));
        drop_with(files, &ids, known, &mut found, &mut seen.dropped);
    }
    for r in files.iter_mut().filter(|f| f.spec.name == "memberships").flat_map(|f| &mut f.rows) {
        if ended.contains(&r.id) {
            let last = r.values.get("ends_on").cloned().unwrap_or_default();
            r.values.insert("billed_through".into(), last);
        } else if r.text("billed_through") == Some(NEVER) {
            // Billed up to the day before it began, which is how Harbor keeps that nothing was billed.
            let before = day(r, "starts_on").and_then(|d| d.pred_opt()).map_or(Value::Null, |d| json!(d.to_string()));
            r.values.insert("billed_through".into(), before);
        }
    }
    problems.splice(0..0, found);
    (gone, asked)
}
