//! A whole rule in a few sentences, as somebody would say it.

use harbor_core::content::Values;
use harbor_core::money;
use serde_json::Value;

fn days(n: i64) -> String {
    if n == 1 { "1 day".into() } else { format!("{n} days") }
}

/// Three names at most. A rule can be for hundreds of clubs.
pub(super) fn listed(names: &[String], what: &str) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] if names.len() <= 3 => format!("{} and {last}", rest.join(", ")),
        _ => format!("{} {what}", names.len()),
    }
}

pub(super) fn amount<'a>(v: &'a Values, field: &str) -> Option<(i64, &'a str)> {
    let m = v.get(field)?;
    Some((m["amount_minor"].as_i64()?, m["currency"].as_str()?))
}

fn said(v: &Values, field: &str) -> Option<String> {
    amount(v, field).map(|(minor, currency)| format!("{} {currency}", money::format(minor, currency)))
}

fn on(plans: &[String]) -> String {
    if plans.is_empty() { String::new() } else { format!(" on {}", listed(plans, "plans")) }
}

fn at(clubs: &[String]) -> String {
    if clubs.is_empty() { String::new() } else { format!(" at {}", listed(clubs, "clubs")) }
}

fn times(n: i64) -> String {
    if n == 1 { "once".into() } else { format!("{n} times") }
}

/// What a freeze rule allows and asks for. `kind` is named when it is not the ordinary freeze.
pub(super) fn freeze(v: &Values, kind: Option<&str>, plans: &[String], clubs: &[String]) -> String {
    let number = |f: &str| v.get(f).and_then(Value::as_i64);
    let yes = |f: &str| v.get(f).and_then(Value::as_bool).unwrap_or(false);
    let text = |f: &str| v.get(f).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
    let counts = yes("counts");
    let year = if text("year") == Some("own") { "each membership year" } else { "any twelve months" };

    let who = match kind {
        Some(kind) => format!("{kind}: members"),
        None => "Members".into(),
    };
    let (on, at) = (on(plans), at(clubs));
    let once = number("max_days").map(|n| format!("{} at a time", days(n)));
    let all = number("days_a_year").filter(|_| counts).map(|n| format!("{} in {year}", days(n)));
    let long = match (once, all) {
        (Some(once), Some(all)) => format!("up to {once} and {all}"),
        (Some(one), None) | (None, Some(one)) => format!("up to {one}"),
        (None, None) => "for as long as they like".into(),
    };
    let cost = match said(v, "monthly_fee").filter(|_| amount(v, "monthly_fee").is_some_and(|m| m.0 > 0)) {
        Some(fee) => format!("for {fee} {}", if yes("fee_once") { "once" } else { "a month" }),
        None => "at no cost".into(),
    };
    let mut out = vec![format!("{who}{on}{at} can freeze {long}, {cost}.")];
    if let Some(n) = number("times_a_year").filter(|_| counts) {
        out.push(format!("They can do it {} in {year}.", times(n)));
    }
    if let Some(n) = number("min_days").filter(|n| *n > 1) {
        out.push(format!("A freeze is at least {}.", days(n)));
    }
    if !counts {
        out.push("It does not count toward the limit in a year.".into());
    }
    match (number("notice_days").unwrap_or(0), number("back_days").unwrap_or(0)) {
        (0, 0) => {}
        (0, back) => out.push(format!("It can start up to {} in the past.", days(back))),
        (notice, _) => out.push(format!("They ask for it at least {} ahead.", days(notice))),
    }
    if text("begins") == Some("month") {
        out.push("It starts on the first day of a month.".into());
    }
    let not: Vec<String> = [
        number("not_first_days").filter(|n| *n > 0).map(|n| format!("in the first {} of a membership", days(n))),
        yes("not_while_owing").then(|| "while a payment is late".into()),
        yes("not_after_notice").then(|| "after a cancellation".into()),
    ]
    .into_iter()
    .flatten()
    .collect();
    match &not[..] {
        [] => {}
        [one] => out.push(format!("They cannot freeze {one}.")),
        [rest @ .., last] => out.push(format!("They cannot freeze {} or {last}.", rest.join(", "))),
    }
    if let Some(paper) = text("paper") {
        out.push(format!("Staff have to see this first: {}.", paper.trim_end_matches('.')));
    }
    if yes("desk_only") {
        out.push("They ask for it at the front desk.".into());
    }
    out.push(if yes("extends_commitment") { "Their shortest stay gets longer by the same time." } else { "Their shortest stay does not get longer." }.into());
    out.join(" ")
}

/// What leaving asks for and costs. The notice and the shortest stay are not here, as they stand on each plan.
pub(super) fn leaving(v: &Values, plans: &[String], clubs: &[String], reasons: &[String]) -> String {
    let number = |f: &str| v.get(f).and_then(Value::as_i64);
    let text = |f: &str| v.get(f).and_then(Value::as_str);
    let mut out = Vec::new();
    let end = if text("ends") == Some("month") { "at the end of the month in which their notice is over" } else { "when their notice is over" };
    out.push(format!("Members{}{} can leave {end}.", on(plans), at(clubs)));
    if let Some(n) = number("cooling_days").filter(|n| *n > 0) {
        out.push(format!("Whoever leaves within {} of joining gets everything back.", days(n)));
    }
    let early = super::rule_find::early(v);
    let early = match text("early_is") {
        _ if early.is_empty() => String::new(),
        Some("months") | Some("amount") => format!("{early}, and never more than what is left"),
        _ if early == "Nothing" => "nothing".into(),
        _ => early,
    };
    if !early.is_empty() {
        out.push(format!("Leaving before the shortest stay is over costs {early}."));
    }
    match reasons {
        [] => {}
        [one] => out.push(format!("It costs nothing when the reason is {one}.")),
        [rest @ .., last] => out.push(format!("It costs nothing when the reason is {} or {last}.", rest.join(", "))),
    }
    let offers: Vec<&str> = v.get("offer").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let offers: Vec<&str> =
        [("freeze", "a freeze"), ("plan", "another plan")].iter().filter(|(code, _)| offers.contains(code)).map(|(_, words)| *words).collect();
    if !offers.is_empty() {
        out.push(format!("Staff offer {} first.", offers.join(" or ")));
    }
    if v.get("desk_only").and_then(Value::as_bool) == Some(true) {
        out.push("They leave at the front desk and not by themselves.".into());
    }
    out.join(" ")
}

/// When somebody may go to another plan.
pub(super) fn changing(v: &Values, from: &[String], into: &[String], clubs: &[String]) -> String {
    let to = if into.is_empty() { "to any other plan".into() } else { format!("to {}", listed(into, "other plans")) };
    let begins = if v.get("begins").and_then(Value::as_str) == Some("month") { "on the first day of a month" } else { "on any day" };
    let mut out = vec![format!("Members{}{} can change {to} {begins}.", on(from), at(clubs))];
    if let Some(n) = v.get("times_a_year").and_then(Value::as_i64) {
        out.push(format!("They can do it {} in any twelve months.", times(n)));
    }
    if v.get("no_cheaper").and_then(Value::as_bool) == Some(true) {
        out.push("They cannot go to a cheaper plan before their shortest stay is over.".into());
    }
    if v.get("desk_only").and_then(Value::as_bool) == Some(true) {
        out.push("They ask for it at the front desk.".into());
    }
    out.join(" ")
}

/// From when somebody else has to agree to an exception.
pub(super) fn exceptions(v: &Values, clubs: &[String]) -> String {
    let at = at(clubs);
    let when: Vec<String> = [
        said(v, "second_amount").map(|m| format!("gives up more than {m}")),
        v.get("second_days").and_then(Value::as_i64).map(|n| format!("goes over a limit by more than {}", days(n))),
    ]
    .into_iter()
    .flatten()
    .collect();
    if when.is_empty() {
        return format!("Exceptions{at} do not need a second person.");
    }
    format!("A second person has to agree when an exception{at} {}.", when.join(" or "))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    fn says(rule: serde_json::Value, kind: Option<&str>, plans: &[&str], clubs: &[&str]) -> String {
        let own = |names: &[&str]| names.iter().map(|n| (*n).to_string()).collect::<Vec<_>>();
        super::freeze(rule.as_object().unwrap(), kind, &own(plans), &own(clubs))
    }

    #[test]
    fn the_common_rule_is_two_sentences() {
        let rule = json!({ "counts": true, "days_a_year": 60, "monthly_fee": { "amount_minor": 1500, "currency": "USD" }, "extends_commitment": true });
        assert_eq!(
            says(rule, None, &["Annual"], &[]),
            "Members on Annual can freeze up to 60 days in any twelve months, for 15.00 USD a month. Their shortest stay gets longer by the same time."
        );
    }

    #[test]
    fn every_limit_is_said() {
        let rule = json!({ "counts": true, "max_days": 30, "days_a_year": 60, "times_a_year": 2, "year": "own", "min_days": 7, "notice_days": 1, "back_days": 9, "begins": "month",
            "not_first_days": 90, "not_while_owing": true, "not_after_notice": true, "paper": "A letter.", "monthly_fee": { "amount_minor": 1500, "currency": "USD" }, "fee_once": true });
        assert_eq!(
            says(rule, Some("Travel"), &["Annual", "Family"], &["A", "B", "C", "D"]),
            "Travel: members on Annual and Family at 4 clubs can freeze up to 30 days at a time and 60 days in each membership year, for 15.00 USD once. \
             They can do it 2 times in each membership year. A freeze is at least 7 days. They ask for it at least 1 day ahead. It starts on the first day of a month. \
             They cannot freeze in the first 90 days of a membership, while a payment is late or after a cancellation. Staff have to see this first: A letter. \
             Their shortest stay does not get longer."
        );
    }

    #[test]
    fn every_rule_says_what_is_left_to_the_front_desk() {
        let said = |desk: bool| {
            let rule = json!({ "desk_only": desk });
            let rule = rule.as_object().unwrap();
            [super::freeze(rule, None, &[], &[]), super::leaving(rule, &[], &[], &[]), super::changing(rule, &[], &[], &[])]
        };
        assert!(said(true).iter().all(|s| s.contains("at the front desk")), "{:?}", said(true));
        assert!(said(false).iter().all(|s| !s.contains("front desk")), "{:?}", said(false));
    }

    #[test]
    fn leaving_is_said_with_its_cost() {
        let own = |names: &[&str]| names.iter().map(|n| (*n).to_string()).collect::<Vec<_>>();
        let says = |rule: serde_json::Value, reasons: &[&str]| super::leaving(rule.as_object().unwrap(), &own(&["Annual"]), &[], &own(reasons));
        assert_eq!(
            says(
                json!({ "cooling_days": 14, "early_is": "part", "early_percent": 50, "ends": "month", "offer": ["plan", "freeze"] }),
                &["Health", "Moved away"]
            ),
            "Members on Annual can leave at the end of the month in which their notice is over. Whoever leaves within 14 days of joining gets everything back. \
             Leaving before the shortest stay is over costs 50% of what is left. It costs nothing when the reason is Health or Moved away. Staff offer a freeze or another plan first."
        );
        assert_eq!(
            says(json!({ "cooling_days": 0, "early_is": "months", "early_months": 1 }), &[]),
            "Members on Annual can leave when their notice is over. Leaving before the shortest stay is over costs 1 month, and never more than what is left."
        );
        assert!(says(json!({ "early_is": "part", "early_percent": 0 }), &[]).ends_with("is over costs nothing."));
        // Nothing is said of an amount that nobody has written yet.
        assert_eq!(says(json!({ "early_is": "amount" }), &[]), "Members on Annual can leave when their notice is over.");
    }

    #[test]
    fn changing_plan_and_exceptions_are_said() {
        let own = |names: &[&str]| names.iter().map(|n| (*n).to_string()).collect::<Vec<_>>();
        assert_eq!(super::changing(json!({}).as_object().unwrap(), &[], &[], &[]), "Members can change to any other plan on any day.");
        assert_eq!(
            super::changing(
                json!({ "begins": "month", "times_a_year": 1, "no_cheaper": true }).as_object().unwrap(),
                &own(&["Annual"]),
                &own(&["Family"]),
                &own(&["North"])
            ),
            "Members on Annual at North can change to Family on the first day of a month. They can do it once in any twelve months. They cannot go to a cheaper plan before their shortest stay is over."
        );
        assert_eq!(super::exceptions(json!({}).as_object().unwrap(), &[]), "Exceptions do not need a second person.");
        assert_eq!(
            super::exceptions(
                json!({ "second_amount": { "amount_minor": 5000, "currency": "USD" }, "second_days": 14 }).as_object().unwrap(),
                &own(&["North"])
            ),
            "A second person has to agree when an exception at North gives up more than 50.00 USD or goes over a limit by more than 14 days."
        );
    }

    #[test]
    fn a_limit_in_a_year_is_not_said_when_the_freeze_does_not_count() {
        let said = says(json!({ "counts": false, "days_a_year": 60, "times_a_year": 2, "back_days": 30 }), Some("Medical"), &[], &[]);
        assert_eq!(
            said,
            "Medical: members can freeze for as long as they like, at no cost. It does not count toward the limit in a year. It can start up to 30 days in the past. Their shortest stay does not get longer."
        );
    }
}
